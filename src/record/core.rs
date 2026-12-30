//! The recorder's pure core (ADR-0003): timestamped events in, output
//! frames, idle cuts and timeline entries out. No I/O, no clock of its own —
//! the executor tells it the time.
//!
//! Events are framebuffer rectangles, `DesktopSize` changes, cursor shapes,
//! the inputs vmlab sent, and the connection going away and coming back.
//! From them the core keeps one source framebuffer and yields frames on a
//! constant clock (D10): the frame due at the end of every `1/fps` interval,
//! repeating the last picture when nothing arrived. Each frame is the source
//! scaled with aspect preserved and letterboxed into the one output size
//! (D11, D17), with the guest's cursor shape drawn at the last position vmlab
//! sent (D12, research 05) and a ripple at each click (D3).
//!
//! With idle compression on (D4, D16) an interval is *idle* when the
//! rectangles it received changed no more than [`IDLE_AREA`] pixels and no
//! input was sent — pixels whose value actually changed, not the area the
//! rectangles cover, since a display may repaint far more than it changes
//! (vmlab-hv's native protocol reports a whole-screen flush for a caret); a run of idle intervals longer than the threshold is cut
//! to its last [`IDLE_KEEP`]. Because idle frames repeat one picture, the
//! core holds back nothing but that picture while a run is open and emits the
//! kept frames when it closes, so a caret or a clock never defeats the cut
//! and a click on a static screen is never cut.
//!
//! An interval in which the guest plays a sound is not idle either. The
//! sound can come a moment after the picture of its time, so
//! [`Core::sound`] takes intervals back out of an open idle run. What the
//! video shows of the wall clock is a list of [`Span`]s, by which
//! [`super::sound::Splice`] cuts the sound at the same places.

use std::collections::VecDeque;
use std::time::Duration;

use image::{RgbImage, imageops};
use serde::{Deserialize, Serialize};

use super::input::InputEvent;
use super::{IDLE_KEEP, Settings, Size};

/// The most source pixels an interval's rectangles may change and still count
/// as idle: a blinking caret, a clock with seconds in a taskbar.
pub const IDLE_AREA: u64 = 64 * 64;

/// How long a click ripple stays on screen.
pub const RIPPLE_DURATION: Duration = Duration::from_millis(500);
/// Ripple geometry, in output pixels: it starts as a disc of this radius...
const RIPPLE_RADIUS_START: f64 = 10.0;
/// ...and grows to this radius as it fades.
const RIPPLE_RADIUS_END: f64 = 44.0;
/// Ripple colour (an amber that reads on light and dark desktops alike).
pub const RIPPLE_RGB: [u8; 3] = [255, 170, 0];

/// One output frame: packed `R G B` bytes, `size.width * size.height * 3`.
#[derive(Clone, PartialEq, Eq)]
pub struct Frame {
    pub rgb: Vec<u8>,
}

impl std::fmt::Debug for Frame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Frame({} bytes)", self.rgb.len())
    }
}

/// The most memory the frames waiting for the encoder may take. The clock
/// task holds one batch while it writes it and the core queues the next, so a
/// recording holds at most twice this in frames.
pub const QUEUE_BYTES: usize = 256 * 1024 * 1024;

/// The most distinct frames that wait for the encoder, whatever their size.
pub const QUEUE_FRAMES: usize = 120;

/// A run of equal frames: one picture and how many times it is shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub frame: Frame,
    pub count: u64,
}

/// The frames due, in order, as runs of equal frames. Its memory is one
/// picture for each run, however many frames it stands for: a late clock or
/// an idle stretch written out whole is one run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Frames {
    runs: Vec<Run>,
}

impl Frames {
    /// The runs, in order: what the encoder writes.
    pub fn runs(&self) -> &[Run] {
        &self.runs
    }

    /// How many pictures this holds in memory.
    pub fn held(&self) -> usize {
        self.runs.len()
    }

    /// How many frames this stands for.
    pub fn len(&self) -> usize {
        let frames = self.runs.iter().map(|r| r.count).sum::<u64>();
        usize::try_from(frames).unwrap_or(usize::MAX)
    }

    pub fn is_empty(&self) -> bool {
        self.runs.is_empty()
    }

    /// Every frame in order, a run's picture once for each of its frames.
    pub fn iter(&self) -> impl Iterator<Item = &Frame> {
        self.runs.iter().flat_map(|r| {
            std::iter::repeat_n(&r.frame, usize::try_from(r.count).unwrap_or(usize::MAX))
        })
    }

    pub fn last(&self) -> Option<&Frame> {
        self.runs.last().map(|r| &r.frame)
    }

    /// Take the last frame off.
    pub fn pop(&mut self) -> Option<Frame> {
        let last = self.runs.last_mut()?;
        if last.count > 1 {
            last.count -= 1;
            return Some(last.frame.clone());
        }
        self.runs.pop().map(|r| r.frame)
    }

    /// Add `count` frames showing `frame`. They join the last run when the
    /// picture is the same. Returns `false`, and adds nothing, when that
    /// would hold more than `limit` pictures.
    fn push(&mut self, frame: Frame, count: u64, limit: usize) -> bool {
        let full = self.runs.len() >= limit;
        match self.runs.last_mut() {
            Some(last) if last.frame == frame => last.count += count,
            _ if full => return false,
            _ => self.runs.push(Run { frame, count }),
        }
        true
    }

    /// Show the last picture for `count` more frames.
    fn hold(&mut self, count: u64) {
        if let Some(last) = self.runs.last_mut() {
            last.count += count;
        }
    }
}

impl std::ops::Index<usize> for Frames {
    type Output = Frame;

    fn index(&self, index: usize) -> &Frame {
        self.iter().nth(index).expect("frame index out of range")
    }
}

/// An idle stretch that was shortened: wall-clock bounds and what it became.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cut {
    pub wall_start: f64,
    pub wall_end: f64,
    pub kept: f64,
}

/// Intervals that follow each other in the video, `from` included and `to`
/// not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub from: u64,
    pub to: u64,
}

/// One input in the timeline: when it happened in the output video (through
/// any cuts), when on the wall clock, and what it was.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimelineEntry {
    /// Seconds into the output video.
    pub at: f64,
    /// Seconds since the recording started, wall clock.
    pub wall: f64,
    #[serde(flatten)]
    pub event: InputEvent,
}

/// The guest's hardware cursor as the display last described it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CursorShape {
    pub hotspot: (u16, u16),
    pub width: u16,
    pub height: u16,
    /// Premultiplied-alpha RGBA: what a Linux guest uploads to the virtio-gpu
    /// cursor plane (DRM's default plane blend mode) and what QEMU relays,
    /// measured live on GNOME and KDE (acceptance F2). A RichCursor's 1-bit
    /// mask yields alpha 0 or 255, which is premultiplied and straight alike.
    pub rgba: Vec<u8>,
}

impl CursorShape {
    /// Whether `other` is QEMU re-announcing this shape rather than the guest
    /// defining one: the same pixels with the hotspot zeroed. QEMU 11 sends
    /// exactly that at a virtio-gpu reset and alongside every `DesktopSize`
    /// through a reboot (acceptance F1), long after the guest that drew the
    /// shape is gone. A guest redefining its cursor after a mode change sends
    /// its real hotspot, so it passes; a shape whose own hotspot is (0,0)
    /// cannot be told apart and is treated as stale, hidden rather than
    /// drawn wrongly, until the guest sends a different shape.
    fn is_stale_resend_of(&self, other: &CursorShape) -> bool {
        other.hotspot == (0, 0)
            && other.width == self.width
            && other.height == self.height
            && other.rgba == self.rgba
    }
}

/// What comes without a picture, and waits for its interval: see
/// [`Core::later`].
#[derive(Debug, Clone)]
pub(super) enum Later {
    Input(InputEvent),
    Cursor(CursorShape),
    Pointer { x: i64, y: i64, visible: bool },
}

/// The most of them that wait.
const MOST_LATER: usize = 1024;

#[derive(Debug, Clone)]
struct Ripple {
    /// Source (framebuffer) coordinates.
    x: i64,
    y: i64,
    start: Duration,
}

/// The pure core. Every method taking an `at` or `now` is a wall-clock
/// offset from the recording's start; the core tolerates them arriving a
/// little out of order by never stepping backwards.
pub struct Core {
    settings: Settings,
    /// Frame interval.
    dt: Duration,
    /// The source framebuffer as last painted; `None` before the first
    /// `DesktopSize` or connection told us a size.
    fb: Option<RgbImage>,
    /// Keep the current picture and its overlay mapping until new pixels arrive.
    pending_size: Option<Size>,
    /// Whether `fb` changed since `scaled` was computed.
    fb_dirty: bool,
    /// The letterboxed, scaled source — the frame without overlays.
    scaled: Option<Vec<u8>>,
    /// Source pixels painted in the current interval.
    dirty_area: u64,
    input_in_interval: bool,
    cursor: Option<CursorShape>,
    /// The last shape the guest itself defined, kept while `cursor` is
    /// hidden so a stale re-announcement of it can be recognised.
    defined: Option<CursorShape>,
    /// Last pointer position vmlab sent — or the guest reported, where the
    /// display says (vmlab-hv's native protocol) — source coordinates.
    pointer: Option<(i64, i64)>,
    /// The guest hid its pointer (vmlab-hv's native protocol).
    pointer_hidden: bool,
    ripples: Vec<Ripple>,
    /// What waits for its interval, in the order of its times.
    later: VecDeque<(Duration, Later)>,
    /// Intervals whose end has been processed.
    intervals: u64,
    /// Output video length so far.
    video: Duration,
    /// The first interval of the open idle run, if any.
    idle: Option<u64>,
    /// The picture of the open idle run, as its last interval showed it: what
    /// ends the run is not in it. `None` before its first interval.
    still: Option<Frame>,
    /// An event came since `still` was composed.
    still_stale: bool,
    /// The guest plays a sound up to this interval, which is not included.
    sound_until: u64,
    /// What the video shows, not yet taken.
    spans: Vec<Span>,
    /// [`Core::finish`] was called: no further interval is processed.
    finished: bool,
    cuts: Vec<Cut>,
    timeline: Vec<TimelineEntry>,
    /// The frames due and not yet taken, never more than `queue_limit`
    /// pictures.
    out: Frames,
    /// The most pictures `out` holds.
    queue_limit: usize,
    /// Frames that show the picture before them because `out` was full.
    dropped: u64,
    /// Native recording waits for guest pixels, excluding host placeholders.
    waiting_for_frame: bool,
    /// The interval that the first frame of the video shows.
    first: Option<u64>,
}

impl Core {
    pub fn new(settings: Settings) -> Self {
        let dt = Duration::from_nanos(1_000_000_000 / u64::from(settings.fps));
        let frame_bytes = settings.size.width as usize * settings.size.height as usize * 3;
        let queue_limit = (QUEUE_BYTES / frame_bytes.max(1)).clamp(2, QUEUE_FRAMES);
        Self {
            settings,
            dt,
            fb: None,
            pending_size: None,
            fb_dirty: false,
            scaled: None,
            dirty_area: 0,
            input_in_interval: false,
            cursor: None,
            defined: None,
            pointer: None,
            pointer_hidden: false,
            ripples: Vec::new(),
            later: VecDeque::new(),
            intervals: 0,
            video: Duration::ZERO,
            idle: None,
            still: None,
            still_stale: false,
            sound_until: 0,
            spans: Vec::new(),
            finished: false,
            cuts: Vec::new(),
            timeline: Vec::new(),
            out: Frames::default(),
            queue_limit,
            dropped: 0,
            waiting_for_frame: false,
            first: None,
        }
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Suppress initial output until guest pixels arrive. Set before the
    /// clock starts, only for a source that distinguishes host placeholders.
    pub fn wait_for_frame(&mut self) {
        self.waiting_for_frame = true;
    }

    /// Output video length so far, cuts applied.
    pub fn video_duration(&self) -> Duration {
        self.video
    }

    /// The interval that the video starts with, and when that is, as an
    /// offset from the start of the recording. `None` while it waits for the
    /// guest's first pixels.
    pub(super) fn origin(&self) -> Option<(u64, Duration)> {
        self.first.map(|interval| (interval, self.due(interval)))
    }

    /// The end of the last interval, as an offset from the start of the
    /// recording.
    pub(super) fn end(&self) -> Duration {
        self.interval_start()
    }

    /// What the video shows since the last call, up to `now`. An open idle
    /// run is not in it yet.
    pub(super) fn take_spans(&mut self, now: Duration) -> Vec<Span> {
        self.advance(now);
        std::mem::take(&mut self.spans)
    }

    /// The most pictures that wait for the encoder: [`QUEUE_BYTES`] of
    /// frames at the output size, at least 2 and at most [`QUEUE_FRAMES`].
    pub fn queue_limit(&self) -> usize {
        self.queue_limit
    }

    /// How many frames show the picture before them instead of their own,
    /// because the encoder took frames slower than the clock made them and
    /// the queue was full. The video keeps its length.
    pub fn dropped_frames(&self) -> u64 {
        self.dropped
    }

    pub fn cuts(&self) -> &[Cut] {
        &self.cuts
    }

    pub fn timeline(&self) -> &[TimelineEntry] {
        &self.timeline
    }

    pub(super) fn take_timeline(&mut self) -> Option<(Vec<TimelineEntry>, Vec<Cut>)> {
        self.settings.timeline.then(|| {
            (
                std::mem::take(&mut self.timeline),
                std::mem::take(&mut self.cuts),
            )
        })
    }

    /// Whether a cursor shape is known, so the pointer would be drawn.
    pub fn draws_pointer(&self) -> bool {
        self.cursor.is_some()
    }

    // --- events ---------------------------------------------------------

    /// The connection is up and the server reports a `w`x`h` screen. Also
    /// the first event of a recording. The cursor shape is unknown again
    /// (research 05: a new QEMU, or a reboot, may or may not redefine it).
    pub fn connected(&mut self, at: Duration, w: u16, h: u16) {
        self.event(at);
        self.cursor = None;
        self.pointer_hidden = false;
        self.resize(w, h);
    }

    /// The connection dropped; the last picture holds until it is back.
    pub fn disconnected(&mut self, at: Duration) {
        self.event(at);
        self.cursor = None;
    }

    /// A `DesktopSize` pseudo-rectangle: the screen is now `w`x`h`. The
    /// previous picture stays on screen until the first rectangle of the new
    /// one arrives.
    pub fn desktop_size(&mut self, at: Duration, w: u16, h: u16) {
        self.event(at);
        self.cursor = None;
        self.resize(w, h);
    }

    /// Something happens at `at` that says nothing of the pictures before it.
    /// It waits until its interval is processed, so a picture that was made
    /// earlier and comes after it still has its own place.
    pub(super) fn later(&mut self, at: Duration, what: Later) {
        if self.finished {
            return;
        }
        let place = self.later.partition_point(|(other, _)| *other <= at);
        self.later.insert(place, (at, what));
        // The clock stands still while ffmpeg takes no frame.
        while self.later.len() > MOST_LATER {
            self.advance(self.later[0].0);
        }
    }

    /// Something of the display happens at `at`.
    fn event(&mut self, at: Duration) {
        self.advance(at);
        self.still_stale = true;
    }

    fn resize(&mut self, w: u16, h: u16) {
        let size = Size::new(u32::from(w.max(1)), u32::from(h.max(1)));
        if let Some(fb) = &self.fb {
            self.pending_size = (fb.dimensions() != (size.width, size.height)).then_some(size);
        } else {
            self.fb = Some(RgbImage::new(size.width, size.height));
        }
    }

    /// A Raw rectangle of `B G R x` pixels painted at `(x, y)`. Pixels
    /// outside the current size are dropped rather than failing. Only the
    /// pixels whose value it changes count towards the interval's activity.
    pub fn rect(&mut self, at: Duration, x: u16, y: u16, w: u16, h: u16, bgrx: &[u8]) {
        self.event(at);
        self.waiting_for_frame = false;
        if w == 0 || h == 0 || bgrx.len() < 4 {
            return;
        }
        if let Some(size) = self.pending_size {
            if u32::from(x) >= size.width || u32::from(y) >= size.height {
                return;
            }
            self.pending_size = None;
            self.fb = Some(RgbImage::new(size.width, size.height));
            // Even black pixels matching the empty buffer replace the held picture.
            self.fb_dirty = true;
        }
        let Some(fb) = self.fb.as_mut() else {
            return;
        };
        let stride = fb.width() as usize;
        let x = usize::from(x);
        if x >= stride {
            return;
        }
        // Keep the full source stride when clipping the destination. Chunk
        // before indexing so partial pixels and truncated rows are harmless.
        let (pixels, _) = bgrx.as_chunks::<4>();
        let (dst, _) = fb.as_chunks_mut::<3>();
        let rows = dst.chunks_exact_mut(stride).skip(usize::from(y));
        let mut changed = 0u64;
        for (row, src) in rows.zip(pixels.chunks(usize::from(w))).take(usize::from(h)) {
            for (pixel, &[b, g, r, _]) in row[x..].iter_mut().zip(src) {
                if *pixel != [r, g, b] {
                    *pixel = [r, g, b];
                    changed += 1;
                }
            }
        }
        if changed > 0 {
            self.fb_dirty = true;
            self.dirty_area += changed;
        }
    }

    /// A native cursor shape arrived. The native stream sends the shape again
    /// on pointer moves and reports visibility separately.
    pub fn cursor(&mut self, at: Duration, shape: CursorShape) {
        self.event(at);
        self.show_cursor(shape);
    }

    fn show_cursor(&mut self, shape: CursorShape) {
        self.cursor = Some(shape);
    }

    /// An RFB cursor shape arrived. Suppress QEMU's stale re-announcement
    /// after a display reset.
    pub fn rfb_cursor(&mut self, at: Duration, shape: CursorShape) {
        self.event(at);
        if self
            .defined
            .as_ref()
            .is_some_and(|d| d.is_stale_resend_of(&shape))
        {
            self.cursor = None;
            return;
        }
        self.defined = Some(shape.clone());
        self.cursor = Some(shape);
    }

    /// The display reported where the guest's pointer is and whether it is
    /// shown — vmlab-hv's native protocol does; RFB never says. A move keeps
    /// the interval active, as an input does, so it reaches the video.
    pub fn pointer_state(&mut self, at: Duration, x: i64, y: i64, visible: bool) {
        self.event(at);
        self.place_pointer(x, y, visible);
    }

    fn place_pointer(&mut self, x: i64, y: i64, visible: bool) {
        if self.pointer != Some((x, y)) || self.pointer_hidden == visible {
            self.input_in_interval = true;
        }
        self.pointer = Some((x, y));
        self.pointer_hidden = !visible;
    }

    /// vmlab sent `event` to the display.
    pub fn input(&mut self, at: Duration, event: InputEvent) {
        self.event(at);
        self.take_input(at, event);
    }

    fn take_input(&mut self, at: Duration, event: InputEvent) {
        let at = at.max(self.interval_start());
        match &event {
            InputEvent::Move { x, y } => self.pointer = Some((*x, *y)),
            InputEvent::Click { x, y, .. } => {
                if let (Some(x), Some(y)) = (x, y) {
                    self.pointer = Some((*x, *y));
                }
                if let Some((px, py)) = self.pointer {
                    self.ripples.push(Ripple {
                        x: px,
                        y: py,
                        start: at,
                    });
                }
            }
            InputEvent::Drag { x1, y1, x2, y2 } => {
                self.ripples.push(Ripple {
                    x: *x1,
                    y: *y1,
                    start: at,
                });
                self.ripples.push(Ripple {
                    x: *x2,
                    y: *y2,
                    start: at,
                });
                self.pointer = Some((*x2, *y2));
            }
            InputEvent::Keys { .. } | InputEvent::Text => {}
        }
        self.input_in_interval = true;
        if !self.settings.timeline {
            return;
        }
        // Video time of this moment: what has been emitted, plus what the
        // open idle run will contribute when this input closes it, plus the
        // way into the current interval.
        let pending = self
            .idle
            .map(|start| self.kept(self.length(start, self.intervals)))
            .unwrap_or_default();
        let into = if self.waiting_for_frame {
            Duration::ZERO
        } else {
            at.saturating_sub(self.interval_start())
        };
        self.timeline.push(TimelineEntry {
            at: (self.video + pending + into).as_secs_f64(),
            wall: at.as_secs_f64(),
            event,
        });
    }

    /// The guest plays a sound from `from` to `to`. Both may be past: the
    /// intervals of an open idle run in which it plays are idle no more.
    pub fn sound(&mut self, from: Duration, to: Duration) {
        if self.settings.compress_idle.is_none() {
            return;
        }
        let until = self.interval_at(to) + 1;
        self.sound_until = self.sound_until.max(until);
        let Some(start) = self.idle else {
            return;
        };
        let from = self.interval_at(from).max(start);
        let until = until.min(self.intervals);
        if from >= until {
            return;
        }
        self.close_idle(from);
        self.show_still(from, until);
        self.idle = (until < self.intervals).then_some(until);
    }

    /// The interval that holds `at`.
    fn interval_at(&self, at: Duration) -> u64 {
        let intervals = at.as_nanos() * u128::from(self.settings.fps) / 1_000_000_000;
        u64::try_from(intervals).unwrap_or(u64::MAX - 1)
    }

    // --- the clock ------------------------------------------------------

    /// Process every interval that ended by `now` and return the frames due.
    pub fn tick(&mut self, now: Duration) -> Frames {
        self.advance(now);
        std::mem::take(&mut self.out)
    }

    /// Process every interval that ended by `now`, close any open idle run,
    /// and return the frames due. The last call. A recording stopped before
    /// its first interval ended still gets one frame, so the file it leaves
    /// is a playable video rather than a container with no stream in it.
    pub fn finish(&mut self, now: Duration) -> Frames {
        self.advance(now);
        self.close_idle(self.intervals);
        if self.video.is_zero() {
            self.first.get_or_insert(self.intervals);
            let frame = self.compose(now);
            self.emit(frame, 1);
            self.keep(self.intervals, self.intervals + 1);
        }
        self.finished = true;
        std::mem::take(&mut self.out)
    }

    fn interval_start(&self) -> Duration {
        self.due(self.intervals)
    }

    fn due(&self, interval: u64) -> Duration {
        Duration::from_nanos(interval * 1_000_000_000 / u64::from(self.settings.fps))
    }

    /// Queue `count` frames that show `frame`. When the queue
    /// is full they show the newest queued picture instead: the video keeps
    /// its length and loses the change, and memory stays bounded.
    fn emit(&mut self, frame: Frame, count: u64) {
        if !self.out.push(frame, count, self.queue_limit) {
            self.out.hold(count);
            self.dropped += count;
        }
    }

    /// The intervals `from..to` are in the video: its length, and the span.
    fn keep(&mut self, from: u64, to: u64) {
        self.video += self.length(from, to);
        match self.spans.last_mut() {
            Some(last) if last.to == from => last.to = to,
            _ => self.spans.push(Span { from, to }),
        }
    }

    /// Show the picture of the open idle run in the intervals `from..to`.
    fn show_still(&mut self, from: u64, to: u64) {
        if let Some(frame) = self.still.clone() {
            self.emit(frame, to - from);
            self.keep(from, to);
        }
    }

    /// The length of the intervals `from..to` in the video.
    fn length(&self, from: u64, to: u64) -> Duration {
        Duration::from_nanos(self.dt.as_nanos() as u64 * (to - from))
    }

    /// Process intervals whose end is at or before `now`, each with what
    /// waited for it.
    fn advance(&mut self, now: Duration) {
        while !self.finished {
            let end = self.due(self.intervals + 1);
            while let Some((at, what)) = self
                .later
                .pop_front_if(|(at, _)| *at <= now && *at < end)
            {
                self.still_stale = true;
                match what {
                    Later::Input(event) => self.take_input(at, event),
                    Later::Cursor(shape) => self.show_cursor(shape),
                    Later::Pointer { x, y, visible } => self.place_pointer(x, y, visible),
                }
            }
            if end > now {
                return;
            }
            self.step(end);
        }
    }

    /// Close the interval ending at `end`.
    fn step(&mut self, end: Duration) {
        if self.waiting_for_frame {
            self.intervals += 1;
            self.dirty_area = 0;
            self.input_in_interval = false;
            self.ripples.retain(|r| end < r.start + RIPPLE_DURATION);
            return;
        }
        self.first.get_or_insert(self.intervals);
        let ripple_live = self
            .ripples
            .iter()
            .any(|r| r.start < end && end < r.start + RIPPLE_DURATION);
        let active = self.dirty_area > IDLE_AREA
            || self.input_in_interval
            || ripple_live
            || self.intervals < self.sound_until;
        if self.settings.compress_idle.is_none() || active {
            self.close_idle(self.intervals);
            let frame = self.compose(end);
            self.emit(frame, 1);
            self.keep(self.intervals, self.intervals + 1);
            self.still = None;
        } else {
            self.idle.get_or_insert(self.intervals);
            if self.still.is_none() || self.still_stale {
                self.still = Some(self.compose(end));
                self.still_stale = false;
            }
        }
        self.ripples.retain(|r| end < r.start + RIPPLE_DURATION);
        self.dirty_area = 0;
        self.input_in_interval = false;
        self.intervals += 1;
    }

    /// What an idle run of `len` becomes in the output.
    fn kept(&self, len: Duration) -> Duration {
        match self.settings.compress_idle {
            Some(threshold) if len > threshold => IDLE_KEEP.min(len),
            _ => len,
        }
    }

    /// End the open idle run before the interval `end`: emit the frames it
    /// owes, which are its last ones, and record the cut if it was shortened.
    fn close_idle(&mut self, end: u64) {
        let Some(start) = self.idle.take().filter(|start| *start < end) else {
            return;
        };
        let len = self.length(start, end);
        let kept = self.kept(len);
        let frames = (kept.as_nanos() / self.dt.as_nanos().max(1)) as u64;
        if frames > 0 {
            self.show_still(end - frames, end);
        }
        if self.settings.timeline && kept < len {
            let wall_start = self.due(start);
            self.cuts.push(Cut {
                wall_start: wall_start.as_secs_f64(),
                wall_end: (wall_start + len).as_secs_f64(),
                kept: self.length(0, frames).as_secs_f64(),
            });
        }
    }

    // --- compositing ----------------------------------------------------

    /// How the source maps into the output: scale factor and the offset of
    /// the scaled picture.
    fn placement(&self) -> Option<Placement> {
        let fb = self.fb.as_ref()?;
        Some(Placement::fit(
            Size::new(fb.width(), fb.height()),
            self.settings.size,
        ))
    }

    /// The scaled, letterboxed source, recomputed only when pixels changed.
    fn base(&mut self) -> &[u8] {
        if self.scaled.is_none() || self.fb_dirty {
            let size = self.settings.size;
            let mut out = vec![0u8; (size.width * size.height * 3) as usize];
            if let (Some(fb), Some(p)) = (self.fb.as_ref(), self.placement()) {
                let picture = if p.width == fb.width() && p.height == fb.height() {
                    std::borrow::Cow::Borrowed(fb)
                } else {
                    std::borrow::Cow::Owned(imageops::resize(
                        fb,
                        p.width,
                        p.height,
                        imageops::FilterType::Triangle,
                    ))
                };
                let row_bytes = (p.width * 3) as usize;
                for row in 0..p.height {
                    let src = (row * p.width * 3) as usize;
                    let dst = (((row + p.y) * size.width + p.x) * 3) as usize;
                    out[dst..dst + row_bytes]
                        .copy_from_slice(&picture.as_raw()[src..src + row_bytes]);
                }
            }
            self.scaled = Some(out);
            self.fb_dirty = false;
        }
        self.scaled.as_deref().unwrap_or(&[])
    }

    /// The output frame at wall time `t`: base, ripples, then the pointer on
    /// top so a ripple never tints it.
    fn compose(&mut self, t: Duration) -> Frame {
        let placement = self.placement();
        let mut rgb = self.base().to_vec();
        let size = self.settings.size;
        if let Some(p) = placement {
            for r in &self.ripples {
                if r.start <= t && t < r.start + RIPPLE_DURATION {
                    let progress = (t - r.start).as_secs_f64() / RIPPLE_DURATION.as_secs_f64();
                    let (cx, cy) = p.map(r.x as f64, r.y as f64);
                    draw_ripple(&mut rgb, size, cx, cy, progress);
                }
            }
            if let (Some(cursor), Some((px, py)), false) =
                (self.cursor.as_ref(), self.pointer, self.pointer_hidden)
            {
                draw_cursor(&mut rgb, size, &p, cursor, px, py);
            }
        }
        Frame { rgb }
    }
}

/// Where a source picture lands in the output frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    pub scale: f64,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Placement {
    /// Fit `source` into `output` with aspect preserved, centred.
    pub fn fit(source: Size, output: Size) -> Self {
        let scale = (f64::from(output.width) / f64::from(source.width.max(1)))
            .min(f64::from(output.height) / f64::from(source.height.max(1)));
        let width = ((f64::from(source.width) * scale).round() as u32).clamp(1, output.width);
        let height = ((f64::from(source.height) * scale).round() as u32).clamp(1, output.height);
        Self {
            scale,
            x: (output.width - width) / 2,
            y: (output.height - height) / 2,
            width,
            height,
        }
    }

    /// A source coordinate in output pixels.
    pub fn map(&self, x: f64, y: f64) -> (f64, f64) {
        (
            f64::from(self.x) + x * self.scale,
            f64::from(self.y) + y * self.scale,
        )
    }
}

/// Straight-alpha blend of `colour` over the pixel at `(x, y)`.
fn blend(rgb: &mut [u8], size: Size, x: i64, y: i64, colour: [u8; 3], alpha: f64) {
    if x < 0 || y < 0 || x >= i64::from(size.width) || y >= i64::from(size.height) {
        return;
    }
    let i = ((y as u32 * size.width + x as u32) * 3) as usize;
    for c in 0..3 {
        let base = f64::from(rgb[i + c]);
        rgb[i + c] = (base + (f64::from(colour[c]) - base) * alpha)
            .round()
            .clamp(0.0, 255.0) as u8;
    }
}

/// Premultiplied-alpha blend: `colour` already carries its alpha, so it is
/// added to what is left of the pixel beneath (`src + dst * (1 - a)`).
fn blend_premultiplied(rgb: &mut [u8], size: Size, x: i64, y: i64, colour: [u8; 3], alpha: f64) {
    if x < 0 || y < 0 || x >= i64::from(size.width) || y >= i64::from(size.height) {
        return;
    }
    let i = ((y as u32 * size.width + x as u32) * 3) as usize;
    for c in 0..3 {
        let base = f64::from(rgb[i + c]);
        rgb[i + c] = (f64::from(colour[c]) + base * (1.0 - alpha))
            .round()
            .clamp(0.0, 255.0) as u8;
    }
}

/// Draw the cursor with its hotspot at source `(px, py)`, scaled like the
/// picture (nearest neighbour; cursors are small).
///
/// A shape with an empty side, or with fewer pixels than its size says, comes
/// from the guest and has nothing to draw: it is skipped, not indexed.
fn draw_cursor(rgb: &mut [u8], size: Size, p: &Placement, cursor: &CursorShape, px: i64, py: i64) {
    let pixels = usize::from(cursor.width) * usize::from(cursor.height);
    if pixels == 0 || cursor.rgba.len() < pixels * 4 {
        return;
    }
    let (ox, oy) = p.map(
        px as f64 - f64::from(cursor.hotspot.0),
        py as f64 - f64::from(cursor.hotspot.1),
    );
    let w = (f64::from(cursor.width) * p.scale).ceil().max(1.0) as i64;
    let h = (f64::from(cursor.height) * p.scale).ceil().max(1.0) as i64;
    let (x0, y0) = (ox.round() as i64, oy.round() as i64);
    // Only the part that lands in the frame. The cursor scales with the
    // picture, so on a screen of a few pixels letterboxed into the output a
    // cursor's far edge lies thousands of pixels outside it, and walking the
    // whole of it took seconds a frame (fuzz-coverage D5).
    let rows = y0.saturating_neg().max(0)..h.min(i64::from(size.height).saturating_sub(y0));
    let cols = x0.saturating_neg().max(0)..w.min(i64::from(size.width).saturating_sub(x0));
    for dy in rows {
        let sy = ((dy as f64 / p.scale) as u32).min(u32::from(cursor.height) - 1);
        for dx in cols.clone() {
            let sx = ((dx as f64 / p.scale) as u32).min(u32::from(cursor.width) - 1);
            let i = ((sy * u32::from(cursor.width) + sx) * 4) as usize;
            let a = f64::from(cursor.rgba[i + 3]) / 255.0;
            if a > 0.0 {
                blend_premultiplied(
                    rgb,
                    size,
                    x0.saturating_add(dx),
                    y0.saturating_add(dy),
                    [cursor.rgba[i], cursor.rgba[i + 1], cursor.rgba[i + 2]],
                    a,
                );
            }
        }
    }
}

/// A ripple centred at output `(cx, cy)`, `progress` in `0..1`: a translucent
/// disc that grows and fades, with a brighter rim.
fn draw_ripple(rgb: &mut [u8], size: Size, cx: f64, cy: f64, progress: f64) {
    let radius = RIPPLE_RADIUS_START + (RIPPLE_RADIUS_END - RIPPLE_RADIUS_START) * progress;
    let fade = 1.0 - progress;
    let r = radius.ceil() as i64 + 1;
    let (x0, y0) = (cx.round() as i64, cy.round() as i64);
    for dy in -r..=r {
        for dx in -r..=r {
            let d = ((dx * dx + dy * dy) as f64).sqrt();
            if d > radius {
                continue;
            }
            let rim = if radius - d < 3.0 { 1.0 } else { 0.8 };
            blend(
                rgb,
                size,
                x0.saturating_add(dx),
                y0.saturating_add(dy),
                RIPPLE_RGB,
                (0.95 * fade * rim).clamp(0.0, 1.0),
            );
        }
    }
}

#[cfg(test)]
mod tests;
