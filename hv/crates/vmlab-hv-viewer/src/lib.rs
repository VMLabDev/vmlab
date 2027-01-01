//! Headless display state and input translation. The binary owns the window and GPU.

pub mod app;
pub mod app_shell;
pub mod clipboard;
mod connection;
mod draw;
pub mod dropfiles;
mod grab;
pub mod input;
pub mod menu;
pub mod render;
pub mod shell;
pub mod sound;
mod x11;

pub use draw::Draw;
use std::collections::HashMap;
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use vmlab_hv_display::{Capabilities, Client, FrameFlags, Message, Packet, Rect, SurfaceKind};

pub fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Sends what the viewer says to the file in `VMLAB_VIEWER_LOG`. vmlab starts the viewer
/// without a terminal and names one.
pub fn open_log() {
    let Some(path) = std::env::var_os("VMLAB_VIEWER_LOG") else {
        return;
    };
    match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        // SAFETY: both descriptors are open, and this runs before any other thread.
        Ok(file) => unsafe {
            libc::dup2(file.as_raw_fd(), libc::STDERR_FILENO);
        },
        Err(error) => eprintln!("{}: {error}", Path::new(&path).display()),
    }
}

/// Whether the desktop is that of WSL, where Windows is around it.
pub fn is_wslg(wslg_exists: bool, wayland: Option<&str>) -> bool {
    wslg_exists || wayland.is_some_and(|path| path.starts_with("/mnt/wslg/"))
}

pub fn shm_only(forced: bool, wslg_exists: bool, wayland: Option<&str>) -> bool {
    forced || is_wslg(wslg_exists, wayland)
}

#[cfg(test)]
#[test]
fn shared_memory_that_was_asked_for_is_not_wsl() {
    assert!(is_wslg(true, None));
    assert!(is_wslg(false, Some("/mnt/wslg/runtime-dir/wayland-0")));
    assert!(!is_wslg(false, Some("wayland-0")));
    assert!(shm_only(true, false, None) && !is_wslg(false, None));
}

#[derive(Debug, Clone)]
pub struct Options {
    pub display: PathBuf,
    pub lab_socket: Option<PathBuf>,
    pub machine: Option<String>,
    pub release_chord: String,
    pub shm: bool,
    pub wslg: bool,
    /// The way to draw, from `--draw` or `VMLAB_VIEWER_DRAW`.
    pub draw: Draw,
    /// App mode (W7): the control socket of an app session of the mode
    /// `console`, whose windows this viewer shows, one host window each.
    pub app_control: Option<PathBuf>,
    pub clipboard: Option<clipboard::Mode>,
    pub clipboard_timeout: Duration,
    /// The display socket whose sound this window plays. vmlab gives it for a
    /// machine on a server. That of a machine here plays by itself.
    pub sound: Option<PathBuf>,
}

impl Options {
    pub const HELP: &str = "vmlab-hv-viewer --display PATH [--machine NAME [--lab-socket PATH [--clipboard[=both|host-to-guest|guest-to-host]]]] [--release-chord ctrl+alt] [--shm] [--draw auto|vulkan|x11] [--sound PATH] [--app-control PATH]";

    pub fn parse(args: impl IntoIterator<Item = String>) -> anyhow::Result<Self> {
        let mut args = args.into_iter();
        let (mut display, mut lab_socket, mut machine) = (None, None, None);
        let mut release_chord = "ctrl+alt".to_owned();
        let (mut shm, mut draw) = (false, None);
        let (mut app_control, mut clipboard, mut sound) = (None, None, None);
        let mut clipboard_timeout = clipboard::LAB_TIMEOUT;
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--display" => {
                    display = Some(PathBuf::from(
                        args.next()
                            .ok_or_else(|| invalid("--display needs a path"))?,
                    ))
                }
                "--lab-socket" => {
                    lab_socket = Some(PathBuf::from(
                        args.next()
                            .ok_or_else(|| invalid("--lab-socket needs a path"))?,
                    ))
                }
                "--machine" => {
                    machine = Some(
                        args.next()
                            .ok_or_else(|| invalid("--machine needs a name"))?,
                    )
                }
                "--release-chord" => {
                    release_chord = args.next().ok_or_else(|| {
                        invalid("--release-chord needs QEMU key names joined by +")
                    })?
                }
                "--shm" => shm = true,
                "--sound" => {
                    sound = Some(PathBuf::from(
                        args.next().ok_or_else(|| invalid("--sound needs a path"))?,
                    ))
                }
                "--draw" => {
                    draw = Some(
                        args.next()
                            .ok_or_else(|| invalid("--draw needs auto, vulkan or x11"))?,
                    )
                }
                "--app-control" => {
                    app_control = Some(PathBuf::from(
                        args.next()
                            .ok_or_else(|| invalid("--app-control needs a path"))?,
                    ))
                }
                "--clipboard-timeout" => {
                    let seconds = args
                        .next()
                        .ok_or_else(|| invalid("--clipboard-timeout needs seconds"))?
                        .parse::<std::num::NonZeroU32>()?;
                    clipboard_timeout = Duration::from_secs(seconds.get().into());
                }
                "--clipboard" | "--clipboard=both" => clipboard = Some(clipboard::Mode::Both),
                "--clipboard=host-to-guest" => clipboard = Some(clipboard::Mode::HostToGuest),
                "--clipboard=guest-to-host" => clipboard = Some(clipboard::Mode::GuestToHost),
                _ => anyhow::bail!("unknown argument {arg}; {}", Self::HELP),
            }
        }
        anyhow::ensure!(
            lab_socket.is_none() || machine.is_some(),
            "--lab-socket needs --machine"
        );
        input::Input::new(&release_chord)?;
        anyhow::ensure!(
            clipboard.is_none() || lab_socket.is_some(),
            "--clipboard needs --lab-socket and --machine"
        );
        // `vmlab console` and `vmlab app` give the environment on, and not this option.
        let draw = draw.or_else(|| std::env::var("VMLAB_VIEWER_DRAW").ok());
        let wslg_exists = Path::new("/mnt/wslg").exists();
        let wayland = std::env::var("WAYLAND_DISPLAY").ok();
        Ok(Self {
            app_control,
            clipboard,
            clipboard_timeout,
            sound,
            display: display.ok_or_else(|| invalid(Self::HELP))?,
            lab_socket,
            machine,
            release_chord,
            shm: shm_only(shm, wslg_exists, wayland.as_deref()),
            wslg: is_wslg(wslg_exists, wayland.as_deref()),
            draw: draw.as_deref().unwrap_or_default().parse()?,
        })
    }
}

pub struct Surface {
    pub id: u64,
    pub width: u32,
    pub height: u32,
    pub fourcc: u32,
    pub stride: u32,
    pub modifier: u64,
    pub kind: SurfaceKind,
    pub buffers: Vec<File>,
    /// Latest complete CPU image, independent of the server's rotating buffers.
    pub pixels: Vec<u8>,
    initialized: bool,
}

impl Surface {
    /// A surface from a SurfaceConfigure or a WindowConfigure, checked.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn configure(
        id: u64,
        width: u32,
        height: u32,
        fourcc: u32,
        stride: u32,
        modifier: u64,
        kind: SurfaceKind,
        buffers: u32,
        fds: Vec<std::os::fd::OwnedFd>,
    ) -> io::Result<Self> {
        if width == 0
            || height == 0
            || width > 16384
            || height > 16384
            || stride < width * 4
            || buffers == 0
            || buffers > 16
            || fds.len() != buffers as usize
            || ![
                vmlab_hv_display::protocol::XRGB8888,
                vmlab_hv_display::protocol::ARGB8888,
            ]
            .contains(&fourcc)
                && !(kind == SurfaceKind::Dmabuf
                    && [
                        vmlab_hv_display::protocol::XBGR8888,
                        vmlab_hv_display::protocol::ABGR8888,
                    ]
                    .contains(&fourcc))
        {
            return Err(invalid("invalid display surface"));
        }
        let size = u64::from(stride) * u64::from(height);
        if size > 256 << 20 {
            return Err(invalid("display surface exceeds 256 MiB"));
        }
        let files: Vec<File> = fds.into_iter().map(File::from).collect();
        if kind == SurfaceKind::Shm
            && (modifier != 0
                || files
                    .iter()
                    .any(|f| f.metadata().map_or(true, |m| m.len() < size)))
        {
            return Err(invalid("invalid shared-memory buffer"));
        }
        Ok(Self {
            id,
            width,
            height,
            fourcc,
            stride,
            modifier,
            kind,
            buffers: files,
            pixels: if kind == SurfaceKind::Shm {
                vec![0; size as usize]
            } else {
                Vec::new()
            },
            initialized: false,
        })
    }

    /// The connection already waited for the fences. Refresh the whole
    /// next buffer because its damage excludes changes in this one.
    fn skip(&mut self, buffer: u32) -> io::Result<()> {
        if buffer as usize >= self.buffers.len() {
            return Err(invalid("frame buffer is out of range"));
        }
        self.initialized = false;
        Ok(())
    }

    /// Take a FrameReady of this surface: wait for its fences, and copy the
    /// damaged rows of a shared-memory buffer into `pixels`. Returns the
    /// damage clipped to the surface, the whole surface for its first frame.
    pub(crate) fn read_frame(
        &mut self,
        buffer: u32,
        damage: Vec<Rect>,
        fences: &[std::os::fd::OwnedFd],
    ) -> io::Result<Vec<Rect>> {
        let file = self
            .buffers
            .get(buffer as usize)
            .ok_or_else(|| invalid("frame buffer is out of range"))?;
        for fd in fences {
            wait_fence(fd.as_raw_fd())?;
        }
        let mut damage: Vec<_> = damage
            .into_iter()
            .filter_map(|r| clip(r, self.width, self.height))
            .collect();
        if !self.initialized {
            damage = vec![Rect {
                x: 0,
                y: 0,
                width: self.width,
                height: self.height,
            }];
        }
        if self.kind == SurfaceKind::Shm {
            for rect in &damage {
                for y in rect.y..rect.y + rect.height {
                    let offset = u64::from(y) * u64::from(self.stride) + u64::from(rect.x) * 4;
                    let row = &mut self.pixels
                        [offset as usize..offset as usize + rect.width as usize * 4];
                    file.read_exact_at(row, offset)?;
                }
            }
        }
        self.initialized = true;
        Ok(damage)
    }
}

#[derive(Clone, Debug)]
pub struct Frame {
    pub surface: u64,
    pub buffer: u32,
    pub seq: u64,
    pub flags: FrameFlags,
    pub damage: Vec<Rect>,
}

#[derive(Default, Debug)]
pub struct Cursor {
    pub width: u32,
    pub height: u32,
    pub hot_x: u32,
    pub hot_y: u32,
    pub argb: Vec<u8>,
    pub x: i32,
    pub y: i32,
    pub visible: bool,
    pub generation: u64,
}

impl Cursor {
    pub fn has_shape(&self) -> bool {
        self.width != 0 && self.height != 0
    }

    /// A local arrow for host placeholder frames without a guest cursor shape.
    pub fn fallback() -> Self {
        let rows = [
            "X...........",
            "XX..........",
            "XOX.........",
            "XOOX........",
            "XOOOX.......",
            "XOOOOX......",
            "XOOOOOX.....",
            "XOOOOOOX....",
            "XOOOOOOOX...",
            "XOOOOXXXXX..",
            "XOOXOX......",
            "XOX.OX......",
            "XX..XOX.....",
            "X...XOX.....",
            ".....XX.....",
            "............",
        ];
        Self {
            width: 12,
            height: 16,
            visible: true,
            generation: u64::MAX,
            argb: rows
                .iter()
                .flat_map(|row| row.bytes())
                .flat_map(|pixel| match pixel {
                    b'X' => [0, 0, 0, 255],
                    b'O' => [255; 4],
                    _ => [0; 4],
                })
                .collect(),
            ..Self::default()
        }
    }
}

pub struct Core {
    pub client: Arc<Client>,
    pub surfaces: HashMap<u64, Surface>,
    pub current: Option<Frame>,
    pub cursor: Cursor,
    pub leds: u32,
    pub input: input::Input,
    resize: Option<(Instant, u32, u32)>,
}

impl Core {
    pub fn host_cursor_visible(&self, pointer_inside: bool) -> bool {
        !pointer_inside || self.current.is_none()
    }

    pub fn use_fallback_cursor(&self) -> bool {
        !self.cursor.has_shape()
            && self
                .current
                .as_ref()
                .is_some_and(|frame| frame.flags.has(FrameFlags::PLACEHOLDER))
    }

    pub fn connect(path: &Path, shm: bool, chord: &str) -> io::Result<Self> {
        Self::new(
            Arc::new(Client::connect(path, Self::capabilities(shm))?),
            chord,
        )
    }

    pub(crate) fn capabilities(shm: bool) -> Capabilities {
        // The console viewer has no window surfaces: app mode asks for them
        // (`app::AppCore::capabilities`).
        let mut caps = Capabilities::ALL.0 & !Capabilities::WINDOWS;
        if shm {
            caps &= !Capabilities::DMABUF_OK;
        }
        Capabilities(caps)
    }

    pub fn new(client: Arc<Client>, chord: &str) -> io::Result<Self> {
        if !client.capabilities.has(Capabilities::FRAMES) {
            return Err(invalid("server did not negotiate frames"));
        }
        Ok(Self {
            client,
            surfaces: HashMap::new(),
            current: None,
            cursor: Cursor::default(),
            leds: 0,
            input: input::Input::new(chord)?,
            resize: None,
        })
    }

    /// Returns a frame whose release is the caller's responsibility, after GPU use.
    pub fn receive(&mut self, packet: Packet) -> io::Result<Option<Frame>> {
        self.receive_for_display(packet, true)
    }

    fn receive_for_display(&mut self, packet: Packet, present: bool) -> io::Result<Option<Frame>> {
        match packet.message {
            Message::SurfaceConfigure {
                surface_id,
                width,
                height,
                drm_fourcc,
                stride,
                modifier,
                kind,
                buffers,
            } => {
                if self.surfaces.keys().any(|id| *id >= surface_id) {
                    return Err(invalid("surface configure id did not increase"));
                }
                let surface = Surface::configure(
                    surface_id, width, height, drm_fourcc, stride, modifier, kind, buffers,
                    packet.fds,
                )?;
                // Keep the displayed surface until its replacement has pixels.
                // At most one displayed and one pending surface are retained.
                let displayed = self.current.as_ref().map(|frame| frame.surface);
                self.surfaces.retain(|id, _| Some(*id) == displayed);
                self.surfaces.insert(surface_id, surface);
            }
            Message::FrameReady {
                surface_id,
                buffer,
                seq,
                flags,
                damage,
                ..
            } => {
                if self.surfaces.keys().max().copied() != Some(surface_id) {
                    return Err(invalid("frame does not name the latest surface"));
                }
                let surface = self
                    .surfaces
                    .get_mut(&surface_id)
                    .ok_or_else(|| invalid("frame has no surface"))?;
                if !present {
                    surface.skip(buffer)?;
                    self.client.release(surface_id, buffer, seq)?;
                    return Ok(None);
                }
                let damage = surface.read_frame(buffer, damage, &packet.fds)?;
                let frame = Frame {
                    surface: surface_id,
                    buffer,
                    seq,
                    flags,
                    damage,
                };
                self.current = Some(frame.clone());
                self.surfaces.retain(|id, _| *id == surface_id);
                return Ok(Some(frame));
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
            }
            Message::CursorState { x, y, visible } => {
                self.cursor.x = x;
                self.cursor.y = y;
                self.cursor.visible = visible;
            }
            Message::LedState { mask } => self.leds = mask & 7,
            _ => return Err(invalid("unexpected server display message")),
        }
        Ok(None)
    }

    pub fn release(&self, frame: &Frame) -> io::Result<()> {
        self.client.release(frame.surface, frame.buffer, frame.seq)
    }

    pub fn send(&self, messages: impl IntoIterator<Item = Message>) -> io::Result<()> {
        if self.client.capabilities.has(Capabilities::INPUT) {
            for message in messages {
                self.client.send(&message)?;
            }
        }
        Ok(())
    }

    pub fn resize(&mut self, now: Instant, width: u32, height: u32) {
        if width > 0 && height > 0 {
            self.resize = Some((now, width.min(16384), height.min(16384)));
        }
    }

    pub fn tick(&mut self, now: Instant) -> io::Result<()> {
        if let Some((when, width, height)) = self.resize
            && now.saturating_duration_since(when) >= Duration::from_millis(200)
        {
            self.send([Message::RequestSize { width, height }])?;
            self.resize = None;
        }
        Ok(())
    }
}

pub fn clip(rect: Rect, width: u32, height: u32) -> Option<Rect> {
    let right = rect.x.saturating_add(rect.width).min(width);
    let bottom = rect.y.saturating_add(rect.height).min(height);
    (right > rect.x && bottom > rect.y).then(|| Rect {
        x: rect.x,
        y: rect.y,
        width: right - rect.x,
        height: bottom - rect.y,
    })
}

pub fn wait_fence(fd: i32) -> io::Result<()> {
    let mut pollfd = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    loop {
        // SAFETY: pollfd points to one live pollfd; the borrowed descriptor stays open.
        let result = unsafe { libc::poll(&mut pollfd, 1, 5000) };
        if result < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
            continue;
        }
        if result < 0 {
            return Err(io::Error::last_os_error());
        }
        if result == 0 {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "display acquire fence timed out",
            ));
        }
        if pollfd.revents & (libc::POLLERR | libc::POLLNVAL) != 0 {
            return Err(invalid("display acquire fence failed"));
        }
        return Ok(());
    }
}
