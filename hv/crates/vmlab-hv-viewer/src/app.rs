//! App mode (apps console W7 to W11): one host window per guest window of an
//! app session. Headless: the shell in `app_shell.rs` owns the winit windows.
//!
//! The core holds a table of window surfaces keyed by window id, where the
//! console core holds one surface. It learns the windows from the app
//! channel (B3), subscribes to each on the display socket (W2), turns host
//! pointer positions into `WindowPointer` (W4), and holds the buttons and
//! keys of a window that just took the host's focus until the guest says it
//! has the focus too, or until [`HOLD`] has passed (B6).
//!
//! P2 (AC9) adds two things. A host window of a resizable guest window can
//! be resized, and the core asks the guest for that size with `resize` (W9);
//! the guest's desktop does not grow, so the guest may answer with a smaller
//! size, which the host window takes once [`SETTLE`] has passed (U7). And a
//! popup (a menu, a drop-down list, a tooltip) is a window with a parent:
//! the core knows where it lies against its root window, so the shell can
//! place its host window there where the host lets a client place windows
//! (X11), or draw it into its root's host window where it does not
//! (Wayland, U8) with [`AppCore::composed`].
//!
//! The app channel's records travel in the framing of the agent's app
//! vocabulary, `len u32 LE | JSON`, with the record names of the design's B3
//! and B5. Time is a parameter of every call that needs it, so the tests
//! drive the hold with instants of their own.
//!
//! AC10 adds the guest window's DPI, by which the host window is sized
//! ([`host_size`]), and files dropped on a host window, which go into the
//! session's drop folder in the guest and are then dropped on the guest
//! window ([`AppCore::plan_drop`]).

use crate::{Cursor, Frame, Surface, invalid};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::sync::Arc;
use std::time::{Duration, Instant};
use vmlab_hv_display::{Capabilities, Client, Message, Packet};

/// How long a window that took the host's focus holds its buttons and keys
/// for the guest's `focused` answer (B6). The answer ends the hold, so this
/// is paid only when none comes. A refused request takes every way of the
/// helper first (the three before the caption click took 240 to 320 ms
/// from the probe on the F6 guest), and a key sent before the answer went
/// to the window that held the foreground.
pub const HOLD: Duration = Duration::from_secs(1);
/// Messages one hold keeps at most. Pointer moves in a row coalesce, so
/// only a flood of clicks and keys reaches it; then the hold ends early.
pub const HOLD_LIMIT: usize = 256;
/// Largest record of the app channel, as the agent's vocabulary has it.
pub const MAX_RECORD: usize = 1024 * 1024;
/// The shortest time between two `resize` requests of one window. A drag of
/// the host window's edge sends many sizes; the last one in a burst is sent
/// when this has passed (W9).
pub const RESIZE_EVERY: Duration = Duration::from_millis(50);
/// How long a host window keeps a size it asked of the guest while the
/// guest's frames have another size. After it, the host window takes the
/// guest's size: the guest refused or clamped the size (U7).
pub const SETTLE: Duration = Duration::from_millis(500);
/// How many parents the core follows to a popup's root window.
const MAX_DEPTH: usize = 8;

/// A record from the app channel (B3, B4, and the records of today).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "record", rename_all = "snake_case")]
pub enum AppEvent {
    Ready {
        #[serde(default)]
        display: Option<String>,
    },
    WindowOpened {
        id: u64,
        #[serde(default)]
        pid: Option<u32>,
        #[serde(default)]
        title: String,
        width: u32,
        height: u32,
        #[serde(default)]
        parent: Option<u64>,
        #[serde(default)]
        resizable: bool,
        #[serde(default)]
        popup: bool,
        #[serde(default)]
        x: i32,
        #[serde(default)]
        y: i32,
        /// Absent from an agent before AC10: 96.
        #[serde(default)]
        dpi: Option<u32>,
    },
    /// A field that is absent did not change. `suspended` is the slot flag
    /// of H6, which the viewer shows as W11 says.
    WindowChanged {
        id: u64,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        minimized: Option<bool>,
        #[serde(default)]
        focused: Option<bool>,
        #[serde(default)]
        suspended: Option<bool>,
        #[serde(default)]
        x: Option<i32>,
        #[serde(default)]
        y: Option<i32>,
        dpi: Option<u32>,
    },
    WindowClosed {
        id: u64,
    },
    WindowRefused {
        reason: String,
    },
    Focused {
        id: u64,
        seq: u64,
        ok: bool,
    },
    Log {
        text: String,
    },
    Diagnostic {
        text: String,
    },
    Exited {
        code: i32,
    },
    Failed {
        msg: String,
    },
    /// The guest folder that files dropped on this session's windows go
    /// into (AC10).
    DropFolder {
        path: String,
    },
    /// The answer to a drop (AC10).
    Dropped {
        id: u64,
        ok: bool,
        detail: String,
    },
    /// A record this viewer does not know. A newer agent may send one.
    #[serde(other)]
    Other,
}

/// A record the viewer sends on the app channel (B5).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "record", rename_all = "snake_case")]
pub enum AppRequest {
    Focus {
        id: u64,
        seq: u64,
    },
    Raise {
        id: u64,
    },
    Close {
        id: u64,
    },
    /// Drop `paths`, copied into the drop folder, on window `id` at pixel
    /// `x`, `y` of its surface (AC10).
    Drop {
        id: u64,
        x: u32,
        y: u32,
        paths: Vec<String>,
    },
    Resize {
        id: u64,
        width: u32,
        height: u32,
    },
}

pub fn encode_request(request: &AppRequest) -> Vec<u8> {
    let json = serde_json::to_vec(request).expect("app request serializes");
    let mut out = Vec::with_capacity(4 + json.len());
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(&json);
    out
}

/// Reassembles app records from the channel's byte stream.
#[derive(Debug, Default)]
pub struct RecordDecoder {
    buf: Vec<u8>,
}

impl RecordDecoder {
    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// The next complete record, or `None` while more bytes are needed. An
    /// error means the stream is unusable.
    pub fn next_event(&mut self) -> io::Result<Option<AppEvent>> {
        if self.buf.len() < 4 {
            return Ok(None);
        }
        let len = u32::from_le_bytes(self.buf[..4].try_into().unwrap()) as usize;
        if len > MAX_RECORD {
            return Err(invalid("app record exceeds 1 MiB"));
        }
        if self.buf.len() < 4 + len {
            return Ok(None);
        }
        let event = serde_json::from_slice(&self.buf[4..4 + len])
            .map_err(|error| invalid(&format!("undecodable app record: {error}")));
        self.buf.drain(..4 + len);
        event.map(Some)
    }
}

/// One guest window and its host window's state.
pub struct AppWindow {
    pub id: u64,
    pub title: String,
    /// The size the app channel gave, then the size of the latest surface.
    pub width: u32,
    pub height: u32,
    pub minimized: bool,
    pub suspended: bool,
    /// The guest window's DPI, 96 at 100 % (AC10).
    pub dpi: u32,
    /// Whether the host may resize it (W9). Never a popup.
    pub resizable: bool,
    /// A menu, a drop-down list or a tooltip of `parent` (P2).
    pub popup: bool,
    /// The window it belongs to, as the app channel gave it.
    pub parent: Option<u64>,
    /// Its top left pixel on the guest desktop.
    pub x: i32,
    pub y: i32,
    /// The size the host window took from the host and asked of the guest,
    /// and when; cleared when a frame has that size or [`SETTLE`] passes.
    pub asked: Option<((u32, u32), Instant)>,
    /// A size not yet sent, for [`RESIZE_EVERY`].
    pending: Option<(u32, u32)>,
    /// When the last `resize` went.
    sent: Option<Instant>,
    /// The displayed surface and at most one pending replacement.
    pub surfaces: BTreeMap<u64, Surface>,
    /// The frame last taken, which names the displayed surface.
    pub current: Option<Frame>,
}

impl AppWindow {
    /// A window with no surface yet, as `window_opened` names it.
    pub fn new(id: u64, title: String, width: u32, height: u32) -> Self {
        Self {
            id,
            title,
            width,
            height,
            minimized: false,
            suspended: false,
            dpi: BASE_DPI,
            resizable: false,
            popup: false,
            parent: None,
            x: 0,
            y: 0,
            asked: None,
            pending: None,
            sent: None,
            surfaces: BTreeMap::new(),
            current: None,
        }
    }

    /// The surface on show, once a frame has arrived.
    pub fn surface(&self) -> Option<&Surface> {
        self.surfaces.get(&self.current.as_ref()?.surface)
    }

    /// The guest window's size: its surface's, else what the app channel
    /// said.
    pub fn size(&self) -> (u32, u32) {
        self.surface()
            .map_or((self.width, self.height), |s| (s.width, s.height))
    }

    /// For a suspended window, a dimmed copy of the surface on show (W11),
    /// with no buffers of its own. None for a window that is not suspended.
    pub fn dimmed_view(&self) -> Option<Surface> {
        let surface = self.surface().filter(|_| self.suspended)?;
        Some(Surface {
            id: surface.id,
            width: surface.width,
            height: surface.height,
            fourcc: surface.fourcc,
            stride: surface.stride,
            modifier: surface.modifier,
            kind: surface.kind,
            buffers: Vec::new(),
            pixels: dimmed(&surface.pixels),
            initialized: true,
        })
    }

    /// The host window's title (W7, W11).
    pub fn host_title(&self, machine: &str) -> String {
        let title = if self.title.is_empty() {
            "untitled"
        } else {
            self.title.as_str()
        };
        if self.suspended {
            format!("{title} - {machine} - suspended, use vmlab console")
        } else {
            format!("{title} - {machine}")
        }
    }
}

/// The DPI of a guest window at 100 %, and the DPI taken when the agent
/// gives none or a value out of range.
pub const BASE_DPI: u32 = 96;

/// The size of a host window, in physical pixels, that shows a guest window
/// of `width` by `height` pixels at `dpi` at the size the host's own windows
/// have on a monitor of `scale` (AC10). A guest at 144 DPI (150 %) on a host
/// at scale 1 shows at two thirds of its pixels; a guest at 96 on a host at
/// scale 2 at twice them. Where the two scales agree (`dpi` is 96 times
/// `scale`) the pixels map one to one, which is the sharp picture.
pub fn host_size(width: u32, height: u32, dpi: u32, scale: f64) -> (u32, u32) {
    let factor = host_factor(dpi, scale);
    let side = |pixels: u32| ((f64::from(pixels) * factor).round() as u32).max(1);
    (side(width), side(height))
}

/// The size of a guest window that a host window of `width` by `height`
/// physical pixels shows, the inverse of [`host_size`]: what a host resize
/// asks of the guest (W9).
pub fn guest_size(width: u32, height: u32, dpi: u32, scale: f64) -> (u32, u32) {
    let factor = host_factor(dpi, scale);
    let side = |pixels: u32| ((f64::from(pixels) / factor).round() as u32).max(1);
    (side(width), side(height))
}

/// Host pixels per guest pixel, with a DPI out of range taken as 96 and a
/// scale that is not positive as 1.
pub fn host_factor(dpi: u32, scale: f64) -> f64 {
    let dpi = if (48..=960).contains(&dpi) {
        dpi
    } else {
        BASE_DPI
    };
    let scale = if scale.is_finite() && scale > 0. {
        scale
    } else {
        1.
    };
    scale * f64::from(BASE_DPI) / f64::from(dpi)
}

/// A guest file name for a host file name (AC10): the characters Windows
/// refuses in a name become `_`, as do control characters, trailing dots and
/// spaces go, and a device name (`CON`, `COM1`, ...) gets a `_` in front.
pub fn guest_file_name(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    while out.ends_with(['.', ' ']) {
        out.pop();
    }
    if out.is_empty() {
        return "dropped".into();
    }
    let stem = out
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit()
            && stem.as_bytes()[3] != b'0');
    if device {
        out.insert(0, '_');
    }
    out
}

/// Files dropped on a host window, as the shell copies them (AC10): each
/// host file and the guest path it goes to, then the drop on the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DropPlan {
    pub window: u64,
    pub x: u32,
    pub y: u32,
    pub copies: Vec<(std::path::PathBuf, String)>,
}

impl DropPlan {
    /// The request to send once every copy is in the guest.
    pub fn request(&self) -> AppRequest {
        AppRequest::Drop {
            id: self.window,
            x: self.x,
            y: self.y,
            paths: self.copies.iter().map(|(_, guest)| guest.clone()).collect(),
        }
    }
}

/// A change the shell acts on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// Open a host window for this guest window.
    Opened(u64),
    /// Close its host window: the guest window closed or its slot ended.
    Closed(u64),
    /// Title, minimized or suspended changed.
    Changed(u64),
    /// The program exited with this code; the session is over.
    Exited(i32),
    /// The session failed; the session is over.
    Failed(String),
    /// A window got no slot, or the program showed no window (B4).
    Refused(String),
    /// A line of the program's output or a diagnostic.
    Log(String),
}

/// What a display packet was.
#[derive(Debug)]
pub enum Received {
    Nothing,
    /// A frame of this window. The caller releases it after its GPU work.
    Frame(u64, Frame),
    /// The window's slot ended: close its host window.
    Gone(u64),
    /// The window cursor changed.
    Cursor,
}

/// The host cursor over an app window (W5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostCursor {
    /// The helper has written no shape yet: the host's own default.
    Default,
    /// The guest hides its cursor.
    Hidden,
    /// Straight RGBA, as winit takes it.
    Shape {
        rgba: Vec<u8>,
        width: u16,
        height: u16,
        hot_x: u16,
        hot_y: u16,
    },
}

impl HostCursor {
    pub fn from_cursor(cursor: &Cursor) -> Self {
        if !cursor.has_shape() {
            return Self::Default;
        }
        if !cursor.visible {
            return Self::Hidden;
        }
        // Premultiplied B G R A words to straight R G B A.
        let rgba = cursor
            .argb
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|&[b, g, r, a]| {
                let a = u32::from(a);
                let straight = |c: u8| {
                    (u32::from(c) * 255 + a / 2)
                        .checked_div(a)
                        .map_or(0, |c| c.min(255) as u8)
                };
                [straight(r), straight(g), straight(b), a as u8]
            })
            .collect();
        Self::Shape {
            rgba,
            width: cursor.width as u16,
            height: cursor.height as u16,
            hot_x: cursor.hot_x as u16,
            hot_y: cursor.hot_y as u16,
        }
    }
}

/// Copy `popup`'s pixels into `pixels`, a picture of `base`'s size and
/// stride, with its top left at `dx`, `dy`, clipped to `base`.
fn compose(pixels: &mut [u8], base: &Surface, popup: &Surface, dx: i32, dy: i32) {
    let x0 = i64::from(dx).max(0);
    let x1 = (i64::from(dx) + i64::from(popup.width)).min(i64::from(base.width));
    if x1 <= x0 {
        return;
    }
    for row in 0..popup.height {
        let y = i64::from(dy) + i64::from(row);
        if y < 0 || y >= i64::from(base.height) {
            continue;
        }
        let src = row as usize * popup.stride as usize + (x0 - i64::from(dx)) as usize * 4;
        let dst = y as usize * base.stride as usize + x0 as usize * 4;
        let len = (x1 - x0) as usize * 4;
        if let (Some(from), Some(to)) = (
            popup.pixels.get(src..src + len),
            pixels.get_mut(dst..dst + len),
        ) {
            to.copy_from_slice(from);
        }
    }
}

/// The pixels of a suspended window, dimmed to half (W11).
pub fn dimmed(pixels: &[u8]) -> Vec<u8> {
    pixels
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|&[b, g, r, a]| [b / 2, g / 2, r / 2, a])
        .collect()
}

struct Hold {
    window: u64,
    seq: u64,
    until: Instant,
    queued: Vec<Message>,
}

pub struct AppCore {
    pub client: Arc<Client>,
    pub windows: BTreeMap<u64, AppWindow>,
    /// The window cursor (W5), as the server sends it to a subscribed client.
    pub cursor: Cursor,
    /// The window each window surface belongs to. A surface of a window that
    /// closed stays here, so that a frame in flight is released and dropped.
    owners: BTreeMap<u64, u64>,
    /// The newest surface id of the connection, the console's or a window's.
    last_surface: u64,
    /// The console's newest surface: its frames are released at once.
    console: u64,
    focus: Option<u64>,
    focus_seq: u64,
    /// The guest refused the newest focus request of `focus`: a window of its
    /// own, the Start menu above all, held the guest's foreground (F6).
    focus_refused: bool,
    hold: Option<Hold>,
    keys: BTreeSet<&'static str>,
    buttons: u32,
    /// The session's drop folder in the guest (AC10), once the agent said.
    drop_folder: Option<String>,
    /// Guest names already given in the drop folder: a second file of the
    /// same name gets a number, never the first one's place.
    dropped_names: BTreeSet<String>,
}

impl AppCore {
    /// What an app viewer asks for. Window surfaces are shared memory; the
    /// console's frames, which the server sends any frames client, are
    /// released unread, so dma-buf keeps them off the CPU where it can.
    pub fn capabilities() -> Capabilities {
        Capabilities(
            Capabilities::FRAMES
                | Capabilities::CURSOR
                | Capabilities::INPUT
                | Capabilities::DMABUF_OK
                | Capabilities::STABLE_BUFFERS
                | Capabilities::WINDOWS,
        )
    }

    pub fn new(client: Arc<Client>) -> io::Result<Self> {
        let caps = client.capabilities;
        if !caps.has(Capabilities::FRAMES)
            || !caps.has(Capabilities::WINDOWS)
            || !caps.has(Capabilities::INPUT)
        {
            return Err(invalid(
                "the display server has no window surfaces; it needs a vmlab-hv with the window device",
            ));
        }
        Ok(Self {
            client,
            windows: BTreeMap::new(),
            cursor: Cursor::default(),
            owners: BTreeMap::new(),
            last_surface: 0,
            console: 0,
            focus: None,
            focus_seq: 0,
            focus_refused: false,
            hold: None,
            keys: BTreeSet::new(),
            buttons: 0,
            drop_folder: None,
            dropped_names: BTreeSet::new(),
        })
    }

    /// A new connection after a reconnect: the same windows, subscribed
    /// again, with no surface until the server sends one.
    pub fn reconnect(&mut self, client: Arc<Client>) -> io::Result<()> {
        let mut fresh = Self::new(client)?;
        for (id, mut window) in std::mem::take(&mut self.windows) {
            window.surfaces.clear();
            window.current = None;
            fresh
                .client
                .send(&Message::WindowSubscribe { window: id })?;
            fresh.windows.insert(id, window);
        }
        // The host's focus did not change with the display connection: keys
        // still go to the window that has it (F6).
        fresh.focus = self.focus;
        fresh.focus_seq = self.focus_seq;
        fresh.focus_refused = self.focus_refused;
        fresh.drop_folder = self.drop_folder.take();
        fresh.dropped_names = std::mem::take(&mut self.dropped_names);
        *self = fresh;
        Ok(())
    }

    /// Take one record of the app channel.
    pub fn event(&mut self, event: AppEvent) -> io::Result<Vec<Change>> {
        Ok(match event {
            AppEvent::WindowOpened {
                id,
                title,
                width,
                height,
                parent,
                resizable,
                popup,
                x,
                y,
                dpi,
                ..
            } => {
                if id == 0 || self.windows.contains_key(&id) {
                    return Ok(Vec::new());
                }
                if self.windows.len() >= vmlab_hv_display::MAX_SUBSCRIPTIONS {
                    return Ok(vec![Change::Refused(format!(
                        "window {title:?} not shown: one viewer shows at most {} windows",
                        vmlab_hv_display::MAX_SUBSCRIPTIONS
                    ))]);
                }
                self.client.send(&Message::WindowSubscribe { window: id })?;
                let mut window = AppWindow::new(id, title, width, height);
                window.parent = parent.filter(|p| *p != id);
                window.popup = popup && window.parent.is_some();
                window.resizable = resizable && !window.popup;
                (window.x, window.y) = (x, y);
                window.dpi = dpi.unwrap_or(BASE_DPI);
                self.windows.insert(id, window);
                vec![Change::Opened(id)]
            }
            AppEvent::WindowChanged {
                id,
                title,
                minimized,
                suspended,
                x,
                y,
                dpi,
                ..
            } => {
                let Some(window) = self.windows.get_mut(&id) else {
                    return Ok(Vec::new());
                };
                if let Some(x) = x {
                    window.x = x;
                }
                if let Some(y) = y {
                    window.y = y;
                }
                if let Some(title) = title {
                    window.title = title;
                }
                if let Some(minimized) = minimized {
                    window.minimized = minimized;
                }
                if let Some(suspended) = suspended {
                    window.suspended = suspended;
                }
                if let Some(dpi) = dpi {
                    window.dpi = dpi;
                }
                vec![Change::Changed(id)]
            }
            AppEvent::WindowClosed { id } => {
                if self.windows.contains_key(&id) {
                    self.client
                        .send(&Message::WindowUnsubscribe { window: id })?;
                }
                self.forget(id)?
            }
            AppEvent::Focused { id, seq, ok } => {
                if self.focus == Some(id) && self.focus_seq == seq {
                    self.focus_refused = !ok;
                }
                // A refusal ends the hold too: the input goes to whatever the
                // guest has in focus, as it would without the hold.
                if self
                    .hold
                    .as_ref()
                    .is_some_and(|hold| hold.window == id && hold.seq == seq)
                {
                    self.flush()?;
                }
                Vec::new()
            }
            AppEvent::WindowRefused { reason } => vec![Change::Refused(reason)],
            AppEvent::Log { text } | AppEvent::Diagnostic { text } => vec![Change::Log(text)],
            AppEvent::Exited { code } => vec![Change::Exited(code)],
            AppEvent::Failed { msg } => vec![Change::Failed(msg)],
            AppEvent::DropFolder { path } => {
                self.drop_folder = Some(path);
                Vec::new()
            }
            AppEvent::Dropped { id, ok, detail } => {
                let title = self.windows.get(&id).map_or("", |w| w.title.as_str());
                vec![Change::Log(if ok {
                    format!("dropped on {title:?}: {detail}")
                } else {
                    format!("the drop on {title:?} failed: {detail}")
                })]
            }
            AppEvent::Ready { .. } | AppEvent::Other => Vec::new(),
        })
    }

    /// Drop a window: its hold, and what the host still holds down in it.
    fn forget(&mut self, id: u64) -> io::Result<Vec<Change>> {
        if self.windows.remove(&id).is_none() {
            return Ok(Vec::new());
        }
        if self.hold.as_ref().is_some_and(|hold| hold.window == id) {
            self.hold = None;
        }
        if self.focus == Some(id) {
            self.focus = None;
            self.release_held()?;
        }
        Ok(vec![Change::Closed(id)])
    }

    /// Take one display packet.
    pub fn receive(&mut self, packet: Packet) -> io::Result<Received> {
        self.receive_for_display(packet, true)
    }

    pub(crate) fn owner(&self, surface: u64) -> Option<u64> {
        self.owners.get(&surface).copied()
    }

    pub(crate) fn receive_for_display(
        &mut self,
        packet: Packet,
        present: bool,
    ) -> io::Result<Received> {
        match packet.message {
            Message::SurfaceConfigure { surface_id, .. } => {
                self.next_surface(surface_id)?;
                self.console = surface_id;
            }
            Message::WindowConfigure {
                window,
                surface_id,
                width,
                height,
                drm_fourcc,
                stride,
                modifier,
                kind,
                buffers,
            } => {
                self.next_surface(surface_id)?;
                self.owners.insert(surface_id, window);
                if let Some(entry) = self.windows.get_mut(&window) {
                    let surface = Surface::configure(
                        surface_id, width, height, drm_fourcc, stride, modifier, kind, buffers,
                        packet.fds,
                    )?;
                    // As the console: keep the displayed surface until its
                    // replacement has pixels.
                    let displayed = entry.current.as_ref().map(|frame| frame.surface);
                    entry.surfaces.retain(|id, _| Some(*id) == displayed);
                    entry.surfaces.insert(surface_id, surface);
                }
            }
            Message::FrameReady {
                surface_id,
                buffer,
                seq,
                flags,
                damage,
                ..
            } => {
                let frame = |damage| Frame {
                    surface: surface_id,
                    buffer,
                    seq,
                    flags,
                    damage,
                };
                if surface_id == self.console && !self.owners.contains_key(&surface_id) {
                    self.client.release(surface_id, buffer, seq)?;
                    return Ok(Received::Nothing);
                }
                let Some(window) = self.owners.get(&surface_id).copied() else {
                    return Err(invalid("frame names no surface of this connection"));
                };
                let Some(entry) = self.windows.get_mut(&window) else {
                    // A frame in flight of a window that closed.
                    self.client.release(surface_id, buffer, seq)?;
                    return Ok(Received::Nothing);
                };
                if entry.surfaces.keys().max().copied() != Some(surface_id) {
                    return Err(invalid("window frame does not name its latest surface"));
                }
                let surface = entry
                    .surfaces
                    .get_mut(&surface_id)
                    .ok_or_else(|| invalid("frame has no surface"))?;
                if !present {
                    surface.skip(buffer)?;
                    self.client.release(surface_id, buffer, seq)?;
                    return Ok(Received::Nothing);
                }
                let damage = surface.read_frame(buffer, damage, &packet.fds)?;
                (entry.width, entry.height) = (surface.width, surface.height);
                let frame = frame(damage);
                entry.current = Some(frame.clone());
                entry.surfaces.retain(|id, _| *id == surface_id);
                return Ok(Received::Frame(window, frame));
            }
            Message::WindowGone { window } => {
                self.owners.retain(|_, owner| *owner != window);
                if self.forget(window)?.is_empty() {
                    return Ok(Received::Nothing);
                }
                return Ok(Received::Gone(window));
            }
            Message::CursorShape {
                width,
                height,
                hot_x,
                hot_y,
                argb,
            } => {
                self.cursor.width = width;
                self.cursor.height = height;
                self.cursor.hot_x = hot_x;
                self.cursor.hot_y = hot_y;
                self.cursor.argb = argb;
                self.cursor.generation += 1;
                return Ok(Received::Cursor);
            }
            Message::CursorState { visible, .. } => {
                if self.cursor.visible != visible {
                    self.cursor.visible = visible;
                    self.cursor.generation += 1;
                    return Ok(Received::Cursor);
                }
            }
            Message::LedState { .. } => {}
            _ => return Err(invalid("unexpected server display message")),
        }
        Ok(Received::Nothing)
    }

    fn next_surface(&mut self, id: u64) -> io::Result<()> {
        if id <= self.last_surface {
            return Err(invalid("surface configure id did not increase"));
        }
        self.last_surface = id;
        Ok(())
    }

    pub fn release(&self, frame: &Frame) -> io::Result<()> {
        self.client.release(frame.surface, frame.buffer, frame.seq)
    }

    /// The pointer moved to `position`, in physical pixels of the host
    /// window of `window`, whose inner size is `inner` (W4).
    pub fn pointer(
        &mut self,
        window: u64,
        position: (f64, f64),
        inner: (u32, u32),
    ) -> io::Result<()> {
        let Some(size) = self
            .windows
            .get(&window)
            .and_then(AppWindow::surface)
            .map(|s| (s.width, s.height))
        else {
            return Ok(());
        };
        let Some(Message::PointerAbs { x, y, .. }) = crate::input::pointer(position, inner, size)
        else {
            return Ok(());
        };
        self.dispatch(window, Message::WindowPointer { window, x, y })
    }

    /// The physical size of the host window of `window` on a monitor of
    /// `scale` (AC10), from the size of its surface, else the size the app
    /// channel gave.
    pub fn host_size(&self, window: u64, scale: f64) -> Option<(u32, u32)> {
        let entry = self.windows.get(&window)?;
        let (width, height) = entry
            .surface()
            .map_or((entry.width, entry.height), |s| (s.width, s.height));
        Some(host_size(width.max(1), height.max(1), entry.dpi, scale))
    }

    /// Files dropped at `position`, in physical pixels of the host window of
    /// `window`, whose inner size is `inner` (AC10): where each goes in the
    /// guest's drop folder, and where on the guest window it is dropped. A
    /// file that is not a regular file (a folder) is refused by name, and so
    /// is a drop before the agent named a drop folder.
    pub fn plan_drop(
        &mut self,
        window: u64,
        files: &[std::path::PathBuf],
        position: (f64, f64),
        inner: (u32, u32),
    ) -> Result<DropPlan, String> {
        let folder = self.drop_folder.clone().ok_or(
            "the guest named no folder for dropped files (an agent before AC10?)".to_string(),
        )?;
        let size = self
            .windows
            .get(&window)
            .and_then(AppWindow::surface)
            .map(|s| (s.width, s.height))
            .ok_or("the window shows nothing yet")?;
        let Some(Message::PointerAbs { x, y, .. }) = crate::input::pointer(position, inner, size)
        else {
            return Err("the drop point is not on the window".into());
        };
        let mut copies = Vec::new();
        for file in files {
            let shown = file.display();
            if !file.is_file() {
                return Err(format!("{shown}: only files are dropped, not folders"));
            }
            let host = file
                .to_str()
                .ok_or_else(|| format!("{shown}: the path is not UTF-8"))?;
            let name = file
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| format!("{shown}: the name is not UTF-8"))?;
            let name = self.unique_name(&guest_file_name(name));
            copies.push((
                std::path::PathBuf::from(host),
                format!("{}\\{name}", folder.trim_end_matches('\\')),
            ));
        }
        if copies.is_empty() {
            return Err("nothing was dropped".into());
        }
        Ok(DropPlan {
            window,
            x,
            y,
            copies,
        })
    }

    /// `name`, or `stem (2).ext`, `stem (3).ext`, ... when a file of the
    /// session already took it. Windows compares names without case.
    fn unique_name(&mut self, name: &str) -> String {
        let (stem, ext) = match name.rfind('.') {
            Some(dot) if dot > 0 => name.split_at(dot),
            _ => (name, ""),
        };
        let mut candidate = name.to_string();
        let mut n = 1;
        while !self.dropped_names.insert(candidate.to_lowercase()) {
            n += 1;
            candidate = format!("{stem} ({n}){ext}");
        }
        candidate
    }

    /// The pointer entered a host window: raise its guest window, so that a
    /// click lands on it and not on a guest window above it (B6).
    pub fn entered(&self, window: u64) -> Vec<AppRequest> {
        // A popup is on top already, and raising a menu may close it.
        if self.windows.get(&window).is_some_and(|w| !w.popup) {
            vec![AppRequest::Raise { id: window }]
        } else {
            Vec::new()
        }
    }

    /// A host window gained or lost the host's focus. A window that gains it
    /// is raised as well as focused: on a seat with a keyboard and no
    /// pointer, no pointer enters the window to raise it (F6).
    pub fn focus(
        &mut self,
        window: u64,
        focused: bool,
        now: Instant,
    ) -> io::Result<Vec<AppRequest>> {
        // A popup takes no focus of its own: its root keeps it in the guest.
        if self.windows.get(&window).is_none_or(|w| w.popup) {
            return Ok(Vec::new());
        }
        if focused {
            self.flush()?;
            if self.focus.is_some_and(|other| other != window) {
                self.release_held()?;
            }
            self.focus = Some(window);
            self.focus_seq += 1;
            self.focus_refused = false;
            self.hold = Some(Hold {
                window,
                seq: self.focus_seq,
                until: now + HOLD,
                queued: Vec::new(),
            });
            return Ok(vec![
                AppRequest::Raise { id: window },
                AppRequest::Focus {
                    id: window,
                    seq: self.focus_seq,
                },
            ]);
        }
        if self.focus == Some(window) {
            self.flush()?;
            self.focus = None;
            self.release_held()?;
        }
        Ok(Vec::new())
    }

    /// A key of the host keyboard, while `window` has the host's focus (W8:
    /// no grab, so the host keeps its own shortcuts). The host sends a key
    /// only to the window that has its keyboard focus, so a press on a
    /// window the core does not hold as focused (its focus event was missed,
    /// or a display reconnect came between) takes the focus first, as
    /// [`focus`](Self::focus) does, and waits in its hold (F6). So does a
    /// press on a window whose focus the guest refused: what held the guest's
    /// foreground then (on a fresh Windows profile, the Start menu that opens
    /// at the first logon) may be gone now, and on a seat with no pointer no
    /// click can give the focus instead. Returns the requests for the guest
    /// that this takes.
    pub fn key(
        &mut self,
        window: u64,
        evdev: u32,
        down: bool,
        now: Instant,
    ) -> io::Result<Vec<AppRequest>> {
        let mut requests = Vec::new();
        let retry = self.focus == Some(window) && self.focus_refused && self.hold.is_none();
        if self.focus != Some(window) || (down && retry) {
            if !down {
                return Ok(requests);
            }
            requests = self.focus(window, true, now)?;
            if self.focus != Some(window) {
                return Ok(requests);
            }
        }
        let Some(key) = crate::input::qcode(evdev) else {
            return Ok(requests);
        };
        if down {
            self.keys.insert(key);
        } else if !self.keys.remove(key) {
            return Ok(requests);
        }
        self.dispatch(
            window,
            Message::Key {
                qcode: key.into(),
                down,
            },
        )?;
        Ok(requests)
    }

    pub fn button(&mut self, window: u64, bit: u32, down: bool) -> io::Result<()> {
        if !self.windows.contains_key(&window) {
            return Ok(());
        }
        if down {
            self.buttons |= bit;
        } else {
            self.buttons &= !bit;
        }
        self.dispatch(window, Message::Buttons { mask: self.buttons })
    }

    pub fn scroll(&mut self, window: u64, dy: i32) -> io::Result<()> {
        if dy == 0 || !self.windows.contains_key(&window) {
            return Ok(());
        }
        self.dispatch(window, Message::Scroll { dx: 0, dy })
    }

    /// End a hold whose time has passed.
    pub fn tick(&mut self, now: Instant) -> io::Result<()> {
        if self.hold.as_ref().is_some_and(|hold| now >= hold.until) {
            self.flush()?;
        }
        Ok(())
    }

    /// When the shell must call [`tick`](Self::tick),
    /// [`resize_requests`](Self::resize_requests) and
    /// [`settled`](Self::settled) next.
    pub fn deadline(&self) -> Option<Instant> {
        let sizes = self.windows.values().flat_map(|w| {
            let pending = w
                .pending
                .and_then(|_| w.sent.map(|sent| sent + RESIZE_EVERY));
            let settle = w.asked.map(|(_, at)| at + SETTLE);
            [pending, settle].into_iter().flatten()
        });
        self.hold
            .as_ref()
            .map(|hold| hold.until)
            .into_iter()
            .chain(sizes)
            .min()
    }

    /// The host window of `window` has the inner size `size`, in physical
    /// pixels of a monitor of `scale` (W9). A size the host chose (a drag of
    /// its edge) is asked of the guest in guest pixels ([`guest_size`], at
    /// the window's DPI, AC10), at most one `resize` per [`RESIZE_EVERY`];
    /// the size the shell gave it for the guest window asks nothing.
    pub fn resized(
        &mut self,
        window: u64,
        size: (u32, u32),
        scale: f64,
        now: Instant,
    ) -> Vec<AppRequest> {
        let Some(w) = self.windows.get_mut(&window) else {
            return Vec::new();
        };
        if !w.resizable || size.0 == 0 || size.1 == 0 {
            return Vec::new();
        }
        let current = w.size();
        if size == host_size(current.0, current.1, w.dpi, scale) {
            (w.asked, w.pending) = (None, None);
            return Vec::new();
        }
        let size = guest_size(size.0, size.1, w.dpi, scale);
        if w.asked.is_some_and(|(asked, _)| asked == size) {
            return Vec::new();
        }
        w.asked = Some((size, now));
        if w.sent.is_some_and(|sent| now < sent + RESIZE_EVERY) {
            w.pending = Some(size);
            return Vec::new();
        }
        (w.sent, w.pending) = (Some(now), None);
        vec![AppRequest::Resize {
            id: window,
            width: size.0,
            height: size.1,
        }]
    }

    /// The `resize` requests whose [`RESIZE_EVERY`] has passed.
    pub fn resize_requests(&mut self, now: Instant) -> Vec<AppRequest> {
        let mut out = Vec::new();
        for (&id, w) in &mut self.windows {
            if let Some(size) = w.pending
                && w.sent.is_none_or(|sent| now >= sent + RESIZE_EVERY)
            {
                (w.sent, w.pending) = (Some(now), None);
                out.push(AppRequest::Resize {
                    id,
                    width: size.0,
                    height: size.1,
                });
            }
        }
        out
    }

    /// Whether the host window of `window` takes the size of its guest
    /// window now ([`host_size`]): not while the host keeps a size it asked
    /// and the guest has not answered for [`SETTLE`]. A frame of the asked
    /// size ends the wait.
    pub fn follow(&mut self, window: u64, now: Instant) -> bool {
        let Some(w) = self.windows.get_mut(&window) else {
            return false;
        };
        let size = w.size();
        match w.asked {
            Some((asked, at)) if asked != size && (w.pending.is_some() || now < at + SETTLE) => {
                false
            }
            _ => {
                w.asked = None;
                true
            }
        }
    }

    /// The windows whose asked size the guest did not take within
    /// [`SETTLE`]: their host windows go back to the guest's size (U7).
    pub fn settled(&mut self, now: Instant) -> Vec<u64> {
        let due: Vec<u64> = self
            .windows
            .iter()
            .filter(|(_, w)| {
                w.pending.is_none() && w.asked.is_some_and(|(_, at)| now >= at + SETTLE)
            })
            .map(|(&id, _)| id)
            .collect();
        for &id in &due {
            self.follow(id, now);
        }
        due
    }

    /// The window a popup is shown against: the first window up its parents
    /// that is not a popup. `None` for a window that is not a popup, and for
    /// a popup whose parents have gone.
    pub fn root(&self, window: u64) -> Option<u64> {
        let mut id = window;
        for _ in 0..MAX_DEPTH {
            let w = self.windows.get(&id)?;
            if !w.popup {
                return (id != window).then_some(id);
            }
            id = w.parent?;
        }
        None
    }

    /// Where a popup lies against its root window, in guest pixels.
    pub fn offset(&self, window: u64) -> Option<(i32, i32)> {
        let root = &self.windows[&self.root(window)?];
        let popup = &self.windows[&window];
        Some((popup.x - root.x, popup.y - root.y))
    }

    /// The popups shown against `root`, oldest first.
    pub fn popups_of(&self, root: u64) -> Vec<u64> {
        self.windows
            .keys()
            .copied()
            .filter(|&id| self.root(id) == Some(root))
            .collect()
    }

    /// The picture of `root` with its popups drawn over it at their places,
    /// clipped to it (U8: a host where a client cannot place a window). With
    /// no popup that has pixels, or a surface that is not shared memory,
    /// `None`: the root's own surface is the picture. A suspended root is
    /// dimmed with its popups (W11).
    pub fn composed(&self, root: u64) -> Option<Surface> {
        let window = self.windows.get(&root)?;
        let base = window.surface()?;
        let popups: Vec<(&Surface, (i32, i32))> = self
            .popups_of(root)
            .into_iter()
            .filter_map(|id| Some((self.windows[&id].surface()?, self.offset(id)?)))
            .filter(|(s, _)| s.kind == vmlab_hv_display::SurfaceKind::Shm)
            .collect();
        if popups.is_empty() || base.kind != vmlab_hv_display::SurfaceKind::Shm {
            return None;
        }
        let mut pixels = base.pixels.clone();
        for (popup, (dx, dy)) in popups {
            compose(&mut pixels, base, popup, dx, dy);
        }
        if window.suspended {
            pixels = dimmed(&pixels);
        }
        Some(Surface {
            id: base.id,
            width: base.width,
            height: base.height,
            fourcc: base.fourcc,
            stride: base.stride,
            modifier: base.modifier,
            kind: base.kind,
            buffers: Vec::new(),
            pixels,
            initialized: true,
        })
    }

    /// Whether input of `window` waits for the guest's focus answer.
    pub fn holding(&self, window: u64) -> bool {
        self.hold.as_ref().is_some_and(|hold| hold.window == window)
    }

    fn dispatch(&mut self, window: u64, message: Message) -> io::Result<()> {
        if let Some(hold) = self.hold.as_mut().filter(|hold| hold.window == window) {
            if let (Message::WindowPointer { .. }, Some(last @ Message::WindowPointer { .. })) =
                (&message, hold.queued.last_mut())
            {
                *last = message;
                return Ok(());
            }
            hold.queued.push(message);
            if hold.queued.len() >= HOLD_LIMIT {
                self.flush()?;
            }
            return Ok(());
        }
        self.client.send(&message)
    }

    /// End the hold: send what it kept, in order.
    fn flush(&mut self) -> io::Result<()> {
        if let Some(hold) = self.hold.take() {
            for message in hold.queued {
                self.client.send(&message)?;
            }
        }
        Ok(())
    }

    /// Release in the guest what the host holds down.
    fn release_held(&mut self) -> io::Result<()> {
        for key in std::mem::take(&mut self.keys) {
            self.client.send(&Message::Key {
                qcode: key.into(),
                down: false,
            })?;
        }
        if self.buttons != 0 {
            self.buttons = 0;
            self.client.send(&Message::Buttons { mask: 0 })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_reassemble_and_unknown_ones_pass() {
        let records = [
            r#"{"record":"window_opened","id":5,"pid":9,"title":"Notepad","width":640,"height":480,"parent":null,"resizable":true}"#,
            r#"{"record":"window_changed","id":5,"suspended":true}"#,
            r#"{"record":"focused","id":5,"seq":2,"ok":true}"#,
            r#"{"record":"pending"}"#,
            r#"{"record":"exited","code":3}"#,
        ];
        let mut bytes = Vec::new();
        for record in records {
            bytes.extend((record.len() as u32).to_le_bytes());
            bytes.extend(record.as_bytes());
        }
        let mut decoder = RecordDecoder::default();
        let mut events = Vec::new();
        for byte in bytes {
            decoder.push(&[byte]);
            while let Some(event) = decoder.next_event().unwrap() {
                events.push(event);
            }
        }
        assert_eq!(
            events,
            vec![
                AppEvent::WindowOpened {
                    id: 5,
                    pid: Some(9),
                    title: "Notepad".into(),
                    width: 640,
                    height: 480,
                    parent: None,
                    resizable: true,
                    popup: false,
                    x: 0,
                    y: 0,
                    dpi: None,
                },
                AppEvent::WindowChanged {
                    id: 5,
                    title: None,
                    minimized: None,
                    focused: None,
                    suspended: Some(true),
                    x: None,
                    y: None,
                    dpi: None,
                },
                AppEvent::Focused {
                    id: 5,
                    seq: 2,
                    ok: true
                },
                AppEvent::Other,
                AppEvent::Exited { code: 3 },
            ]
        );
        let mut huge = RecordDecoder::default();
        huge.push(&((MAX_RECORD as u32) + 1).to_le_bytes());
        assert!(huge.next_event().is_err());
    }

    #[test]
    fn requests_have_the_record_names_of_b5() {
        assert_eq!(
            encode_request(&AppRequest::Focus { id: 5, seq: 2 })[4..],
            *br#"{"record":"focus","id":5,"seq":2}"#
        );
        assert_eq!(
            encode_request(&AppRequest::Raise { id: 5 })[4..],
            *br#"{"record":"raise","id":5}"#
        );
        assert_eq!(
            encode_request(&AppRequest::Close { id: 1 })[..4],
            25u32.to_le_bytes()
        );
        assert_eq!(
            encode_request(&AppRequest::Resize {
                id: 5,
                width: 800,
                height: 600
            })[4..],
            *br#"{"record":"resize","id":5,"width":800,"height":600}"#
        );
    }

    /// AC10: a host window shows a guest window at the host's scale.
    #[test]
    fn the_host_window_follows_the_guest_dpi_and_the_host_scale() {
        // The same scale on both sides: pixel for pixel.
        assert_eq!(host_size(800, 600, 96, 1.), (800, 600));
        assert_eq!(host_size(1200, 900, 192, 2.), (1200, 900));
        // A guest at 150 % on a host at 100 %: two thirds.
        assert_eq!(host_size(1200, 900, 144, 1.), (800, 600));
        // A guest at 100 % on a host at 200 %: twice.
        assert_eq!(host_size(800, 600, 96, 2.), (1600, 1200));
        // A guest at 125 % on a host at 150 %.
        assert_eq!(host_size(1000, 500, 120, 1.5), (1200, 600));
        // No DPI or nonsense: 96; a bad scale: 1; never a zero side.
        assert_eq!(host_size(800, 600, 0, 1.), (800, 600));
        assert_eq!(host_size(800, 600, 96, f64::NAN), (800, 600));
        assert_eq!(host_size(1, 1, 960, 1.), (1, 1));
    }

    /// AC10: host names become names Windows takes.
    #[test]
    fn dropped_names_are_names_windows_takes() {
        assert_eq!(guest_file_name("report.pdf"), "report.pdf");
        assert_eq!(guest_file_name("a:b*c?.txt"), "a_b_c_.txt");
        assert_eq!(guest_file_name("tab\there"), "tab_here");
        assert_eq!(guest_file_name("trailing. . "), "trailing");
        assert_eq!(guest_file_name("..."), "dropped");
        assert_eq!(guest_file_name("con.txt"), "_con.txt");
        assert_eq!(guest_file_name("COM3"), "_COM3");
        assert_eq!(guest_file_name("COM0.txt"), "COM0.txt");
        assert_eq!(guest_file_name("console.log"), "console.log");
    }

    #[test]
    fn host_cursor_unpremultiplies_and_follows_visibility() {
        let mut cursor = Cursor::default();
        assert_eq!(HostCursor::from_cursor(&cursor), HostCursor::Default);
        cursor.width = 2;
        cursor.height = 1;
        cursor.hot_x = 1;
        // Half-transparent white, then fully transparent.
        cursor.argb = vec![128, 128, 128, 128, 0, 0, 0, 0];
        assert_eq!(HostCursor::from_cursor(&cursor), HostCursor::Hidden);
        cursor.visible = true;
        assert_eq!(
            HostCursor::from_cursor(&cursor),
            HostCursor::Shape {
                rgba: vec![255, 255, 255, 128, 0, 0, 0, 0],
                width: 2,
                height: 1,
                hot_x: 1,
                hot_y: 0
            }
        );
    }

    #[test]
    fn suspended_windows_are_dimmed_and_say_so() {
        assert_eq!(dimmed(&[200, 100, 51, 255]), vec![100, 50, 25, 255]);
        let mut window = AppWindow::new(1, String::new(), 1, 1);
        assert_eq!(window.host_title("win11"), "untitled - win11");
        window.title = "Notepad".into();
        window.suspended = true;
        assert_eq!(
            window.host_title("win11"),
            "Notepad - win11 - suspended, use vmlab console"
        );
    }
}
