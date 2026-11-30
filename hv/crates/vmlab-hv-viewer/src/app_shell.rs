//! App mode's winit event loop (W7 to W11): one host window per guest window
//! of the app session, no keyboard grab, the window cursor as the host's own.
//! P2 (AC9): a host resize asks the guest for the size (W9), and a popup is a
//! borderless override-redirect window placed against its root on X11, and
//! drawn into its root's host window on Wayland, where a client cannot place
//! a window (U8).
//! The state and every decision are in `app.rs`; this file only moves
//! events between winit, the display connection and the app channel.

use crate::{
    Options,
    app::{AppCore, AppEvent, AppRequest, Change, HostCursor, Received, RecordDecoder},
    clipboard::{LabClipboard, Worker},
    connection::{Connection, Event},
    render::Renderer,
};
use anyhow::{Context, Result, anyhow};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::time::Instant;
use vmlab_hv_display::Rect;
use winit::{
    application::ApplicationHandler,
    dpi::{PhysicalPosition, PhysicalSize},
    event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    platform::{
        scancode::PhysicalKeyExtScancode,
        wayland::{EventLoopExtWayland, WindowAttributesExtWayland},
    },
    window::{CustomCursor, Icon, Window, WindowId},
};

enum UserEvent {
    Display(Event),
    App(AppEvent),
    AppClosed(String),
}

/// One host window. The renderer and its borrowed handles die before the
/// window: fields drop in order.
struct HostWindow {
    renderer: Renderer,
    window: Window,
    pointer: (f64, f64),
    wheel: f64,
    title: String,
}

struct App {
    machine: String,
    core: Option<AppCore>,
    /// Display events before the first connection, and the generation of the
    /// current one.
    generation: u64,
    control: UnixStream,
    windows: BTreeMap<u64, HostWindow>,
    ids: BTreeMap<WindowId, u64>,
    cursor: Option<CustomCursor>,
    clipboard: Option<Worker>,
    exit: Option<Result<i32>>,
    /// Popups are drawn into their root's host window (Wayland, U8).
    compose: bool,
    /// The root each drawn-in popup is shown in, to repaint it when the
    /// popup closes.
    drawn_in: BTreeMap<u64, u64>,
}

impl App {
    fn finish(&mut self, event_loop: &ActiveEventLoop, result: Result<i32>) {
        if self.exit.is_none() {
            self.exit = Some(result);
        }
        event_loop.exit();
    }

    fn request(&mut self, requests: Vec<AppRequest>) -> Result<()> {
        for request in requests {
            self.control
                .write_all(&crate::app::encode_request(&request))
                .context("writing to the app session's control socket")?;
        }
        Ok(())
    }

    fn core(&mut self) -> Result<&mut AppCore> {
        self.core.as_mut().context("display not connected")
    }

    fn change(&mut self, event_loop: &ActiveEventLoop, change: Change) -> Result<()> {
        match change {
            Change::Opened(id) => self.open(event_loop, id)?,
            Change::Closed(id) => self.close(id)?,
            Change::Changed(id) => {
                if let Some(root) = self.drawn_in.get(&id).copied() {
                    return self.paint(root);
                }
                let Some(core) = &self.core else {
                    return Ok(());
                };
                let (Some(entry), Some(host)) = (core.windows.get(&id), self.windows.get_mut(&id))
                else {
                    return Ok(());
                };
                let title = entry.host_title(&self.machine);
                if title != host.title {
                    host.window.set_title(&title);
                    host.title = title;
                }
                if !entry.popup {
                    host.window.set_minimized(entry.minimized);
                }
                // A change of `suspended` repaints the whole picture.
                self.paint(id)?;
                self.place_popups(id);
            }
            Change::Exited(code) => self.finish(event_loop, Ok(code)),
            Change::Failed(message) => {
                self.finish(event_loop, Err(anyhow!("app session failed: {message}")))
            }
            Change::Refused(reason) => eprintln!("vmlab-hv-viewer: {}", printable(&reason)),
            Change::Log(text) => eprintln!("{}", printable(&text)),
        }
        Ok(())
    }

    fn open(&mut self, event_loop: &ActiveEventLoop, id: u64) -> Result<()> {
        let Some(core) = self.core.as_ref() else {
            return Ok(());
        };
        let Some(entry) = core.windows.get(&id) else {
            return Ok(());
        };
        let title = entry.host_title(&self.machine);
        let root = core.root(id).filter(|root| self.windows.contains_key(root));
        if let Some(root) = root
            && self.compose
        {
            // U8: drawn into the root's host window, which takes its input.
            self.drawn_in.insert(id, root);
            return self.paint(root);
        }
        // W9: the size of the guest window; resizable when the guest window is.
        let mut attributes = Window::default_attributes()
            .with_name("dev.vmlab.viewer", "dev.vmlab.viewer")
            .with_window_icon(Some(Icon::from_rgba(
                include_bytes!("../assets/icon.rgba").to_vec(),
                64,
                64,
            )?))
            .with_title(&title)
            .with_resizable(entry.resizable)
            .with_inner_size(PhysicalSize::new(entry.width.max(1), entry.height.max(1)));
        if let Some(position) = root.and_then(|root| self.popup_position(id, root)) {
            // A popup on X11: no frame, out of the window manager's hands,
            // at its place against its root.
            use winit::platform::x11::{WindowAttributesExtX11, WindowType};
            attributes = WindowAttributesExtX11::with_x11_window_type(
                attributes,
                vec![WindowType::PopupMenu],
            );
            attributes = WindowAttributesExtX11::with_override_redirect(attributes, true)
                .with_decorations(false)
                .with_position(position);
        }
        let window = event_loop.create_window(attributes)?;
        let renderer = Renderer::new(&window, false)?;
        self.ids.insert(window.id(), id);
        let host = HostWindow {
            renderer,
            window,
            pointer: (0., 0.),
            wheel: 0.,
            title,
        };
        self.windows.insert(id, host);
        self.apply_cursor(id);
        Ok(())
    }

    fn close(&mut self, id: u64) -> Result<()> {
        if let Some(host) = self.windows.remove(&id) {
            self.ids.remove(&host.window.id());
        }
        if let Some(root) = self.drawn_in.remove(&id) {
            self.paint(root)?;
        }
        Ok(())
    }

    /// Where the host window of popup `id` goes: its root's host window plus
    /// the popup's place against the root in the guest.
    fn popup_position(&self, id: u64, root: u64) -> Option<PhysicalPosition<i32>> {
        let (dx, dy) = self.core.as_ref()?.offset(id)?;
        let at = self.windows.get(&root)?.window.inner_position().ok()?;
        Some(PhysicalPosition::new(at.x + dx, at.y + dy))
    }

    /// Put the host windows of the popups of `id` (or of its root, for a
    /// popup) at their places again: the root moved, on the host or in the
    /// guest.
    fn place_popups(&self, id: u64) {
        let Some(core) = &self.core else {
            return;
        };
        let root = core.root(id).unwrap_or(id);
        for popup in core.popups_of(root) {
            if let (Some(host), Some(position)) =
                (self.windows.get(&popup), self.popup_position(popup, root))
            {
                host.window.set_outer_position(position);
            }
        }
    }

    /// Present the whole picture of host window `id` again: with its popups
    /// drawn in (U8), dimmed when suspended (W11), else its surface.
    fn paint(&mut self, id: u64) -> Result<()> {
        let Some(core) = &self.core else {
            return Ok(());
        };
        let (Some(entry), Some(host)) = (core.windows.get(&id), self.windows.get_mut(&id)) else {
            return Ok(());
        };
        let (Some(frame), Some(surface)) = (&entry.current, entry.surface()) else {
            return Ok(());
        };
        let composed = if self.compose {
            core.composed(id)
        } else {
            None
        };
        let view = composed.or_else(|| entry.dimmed_view());
        let mut frame = frame.clone();
        frame.damage = vec![Rect {
            x: 0,
            y: 0,
            width: surface.width,
            height: surface.height,
        }];
        host.renderer.present(
            &host.window,
            Some(view.as_ref().unwrap_or(surface)),
            Some(&frame),
            &crate::Cursor::default(),
        )
    }

    /// Set the window cursor (W5) as the host cursor of one host window.
    fn apply_cursor(&self, id: u64) {
        let (Some(core), Some(host)) = (&self.core, self.windows.get(&id)) else {
            return;
        };
        match HostCursor::from_cursor(&core.cursor) {
            HostCursor::Default => {
                host.window.set_cursor(winit::window::CursorIcon::Default);
                host.window.set_cursor_visible(true);
            }
            HostCursor::Hidden => host.window.set_cursor_visible(false),
            HostCursor::Shape { .. } => {
                if let Some(cursor) = &self.cursor {
                    host.window.set_cursor(cursor.clone());
                }
                host.window.set_cursor_visible(true);
            }
        }
    }

    fn cursor_changed(&mut self, event_loop: &ActiveEventLoop) {
        let Some(core) = &self.core else {
            return;
        };
        self.cursor = match HostCursor::from_cursor(&core.cursor) {
            HostCursor::Shape {
                rgba,
                width,
                height,
                hot_x,
                hot_y,
            } => match CustomCursor::from_rgba(rgba, width, height, hot_x, hot_y) {
                Ok(source) => Some(event_loop.create_custom_cursor(source)),
                Err(error) => {
                    eprintln!("vmlab-hv-viewer: guest cursor not usable: {error}");
                    None
                }
            },
            _ => None,
        };
        let ids: Vec<u64> = self.windows.keys().copied().collect();
        for id in ids {
            self.apply_cursor(id);
        }
    }

    fn display(&mut self, event_loop: &ActiveEventLoop, event: Event) -> Result<()> {
        match event {
            Event::Connected(generation, client) => {
                self.generation = generation;
                match &mut self.core {
                    Some(core) => core.reconnect(client)?,
                    None => self.core = Some(AppCore::new(client)?),
                }
            }
            Event::Packet(generation, packet) if generation == self.generation => {
                let Some(core) = &mut self.core else {
                    return Ok(());
                };
                match core.receive(packet)? {
                    Received::Nothing => {}
                    Received::Cursor => self.cursor_changed(event_loop),
                    Received::Gone(id) => self.close(id)?,
                    Received::Frame(id, frame) => {
                        let result = self.frame(id, &frame);
                        let core = self.core.as_ref().context("display not connected")?;
                        core.release(&frame)?;
                        result?;
                    }
                }
            }
            Event::Disconnected(generation, error) if generation == self.generation => {
                eprintln!("display disconnected; waiting to reconnect: {error}");
            }
            Event::Gone => self.finish(event_loop, Err(anyhow!("the machine's display went away"))),
            Event::Failed(error) => self.finish(event_loop, Err(error.into())),
            _ => {}
        }
        Ok(())
    }

    /// Show a frame of window `id`: in its own host window, or in its root's
    /// for a drawn-in popup.
    fn frame(&mut self, id: u64, frame: &crate::Frame) -> Result<()> {
        if let Some(root) = self.drawn_in.get(&id).copied() {
            return self.paint(root);
        }
        let now = Instant::now();
        let core = self.core.as_mut().context("display not connected")?;
        // W9: the host window follows the guest window's size, unless it
        // waits for the guest to take a size the host asked (U7).
        let follow = core.follow(id, now);
        let has_popups = self.compose && !core.popups_of(id).is_empty();
        let (Some(entry), Some(host)) = (core.windows.get(&id), self.windows.get_mut(&id)) else {
            return Ok(());
        };
        let surface = entry.surface().context("missing surface")?;
        let size = host.window.inner_size();
        if let Some((width, height)) = follow
            && (size.width, size.height) != (width, height)
        {
            let _ = host
                .window
                .request_inner_size(PhysicalSize::new(width, height));
        }
        if has_popups || entry.suspended {
            return self.paint(id);
        }
        // present waits for the GPU before it returns.
        host.renderer.present(
            &host.window,
            Some(surface),
            Some(frame),
            &crate::Cursor::default(),
        )
    }

    fn window_event(&mut self, id: u64, event: WindowEvent) -> Result<()> {
        let now = Instant::now();
        match event {
            WindowEvent::CloseRequested => self.request(vec![AppRequest::Close { id }])?,
            WindowEvent::Focused(focused) => {
                if let Some(clipboard) = &self.clipboard {
                    clipboard.focus(focused);
                }
                let requests = self.core()?.focus(id, focused, now)?;
                self.request(requests)?;
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if let Some(code) = event.physical_key.to_scancode() {
                    self.core()?
                        .key(id, code, event.state == ElementState::Pressed)?;
                }
            }
            WindowEvent::CursorEntered { .. } => {
                let requests = self.core()?.entered(id);
                self.request(requests)?;
            }
            WindowEvent::CursorMoved { position, .. } => {
                let host = self.windows.get_mut(&id).context("no such window")?;
                host.pointer = (position.x, position.y);
                let size = host.window.inner_size();
                self.core()?
                    .pointer(id, (position.x, position.y), (size.width, size.height))?;
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let bit = match button {
                    MouseButton::Left => 1,
                    MouseButton::Right => 4,
                    MouseButton::Middle => 2,
                    MouseButton::Back => 8,
                    MouseButton::Forward => 16,
                    _ => 0,
                };
                let host = self.windows.get(&id).context("no such window")?;
                let (pointer, size) = (host.pointer, host.window.inner_size());
                let core = self.core()?;
                core.pointer(id, pointer, (size.width, size.height))?;
                core.button(id, bit, state == ElementState::Pressed)?;
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let host = self.windows.get_mut(&id).context("no such window")?;
                host.wheel += match delta {
                    MouseScrollDelta::LineDelta(_, y) => y as f64,
                    MouseScrollDelta::PixelDelta(p) => p.y / 40.,
                };
                let steps = host.wheel.trunc() as i32;
                host.wheel -= steps as f64;
                self.core()?.scroll(id, -steps)?;
            }
            WindowEvent::Resized(size) => {
                if let Some(host) = self.windows.get_mut(&id) {
                    host.renderer.resize();
                    host.window.request_redraw();
                }
                let requests = self.core()?.resized(id, (size.width, size.height), now);
                self.request(requests)?;
            }
            WindowEvent::Moved(_) => self.place_popups(id),
            WindowEvent::Occluded(occluded) => {
                if let Some(host) = self.windows.get_mut(&id) {
                    host.renderer.occluded(occluded);
                    if !occluded {
                        host.window.request_redraw();
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                if let Some(host) = self.windows.get_mut(&id) {
                    host.renderer
                        .present(&host.window, None, None, &crate::Cursor::default())?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, _: &ActiveEventLoop) {}

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        let result = match event {
            UserEvent::Display(event) => self.display(event_loop, event),
            UserEvent::App(event) => (|| -> Result<()> {
                let Some(core) = &mut self.core else {
                    // Records before the display connects wait in the
                    // channel's reader: see `run`, which connects first.
                    return Err(anyhow!("app record before the display connected"));
                };
                for change in core.event(event)? {
                    self.change(event_loop, change)?;
                }
                Ok(())
            })(),
            UserEvent::AppClosed(reason) => {
                self.finish(event_loop, Err(anyhow!("app session ended: {reason}")));
                Ok(())
            }
        };
        if let Err(error) = result {
            self.finish(event_loop, Err(error));
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, window: WindowId, event: WindowEvent) {
        let Some(id) = self.ids.get(&window).copied() else {
            return;
        };
        if let Err(error) = self.window_event(id, event) {
            self.finish(event_loop, Err(error));
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        let (mut failed, mut requests, mut settled) = (None, Vec::new(), Vec::new());
        if let Some(core) = &mut self.core {
            if let Err(error) = core.tick(now) {
                failed = Some(anyhow::Error::from(error));
            }
            requests = core.resize_requests(now);
            settled = core.settled(now);
        }
        // U7: the guest kept another size; the host window takes it.
        for (id, (width, height)) in settled {
            if let Some(host) = self.windows.get(&id) {
                let _ = host
                    .window
                    .request_inner_size(PhysicalSize::new(width, height));
            }
        }
        if let Err(error) = self.request(requests) {
            failed.get_or_insert(error);
        }
        if let Some(error) = failed {
            self.finish(event_loop, Err(error));
        }
        event_loop.set_control_flow(match self.core.as_ref().and_then(AppCore::deadline) {
            Some(deadline) => ControlFlow::WaitUntil(deadline),
            None => ControlFlow::Wait,
        });
    }
}

/// vmlab's own lines: every control character but tab becomes U+FFFD.
fn printable(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_control() && c != '\t' {
                '\u{fffd}'
            } else {
                c
            }
        })
        .collect()
}

/// Read the app channel and hand each record to the event loop. Records
/// wait until the display has connected, so that a `window_opened` always
/// finds the core.
fn read_control(
    mut stream: UnixStream,
    proxy: EventLoopProxy<UserEvent>,
    connected: std::sync::mpsc::Receiver<()>,
) {
    if connected.recv().is_err() {
        return;
    }
    let mut decoder = RecordDecoder::default();
    let mut buf = [0; 16 * 1024];
    let reason = loop {
        let n = match stream.read(&mut buf) {
            Ok(0) => break "the control socket closed".to_owned(),
            Ok(n) => n,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => break format!("reading the control socket: {error}"),
        };
        decoder.push(&buf[..n]);
        loop {
            match decoder.next_event() {
                Ok(Some(event)) => {
                    if proxy.send_event(UserEvent::App(event)).is_err() {
                        return;
                    }
                }
                Ok(None) => break,
                Err(error) => {
                    let _ = proxy.send_event(UserEvent::AppClosed(error.to_string()));
                    return;
                }
            }
        }
    };
    let _ = proxy.send_event(UserEvent::AppClosed(reason));
}

/// Run app mode. Returns the program's exit code (B3).
pub fn run(options: Options) -> Result<i32> {
    let path = options
        .app_control
        .clone()
        .context("app mode needs --app-control")?;
    let control =
        UnixStream::connect(&path).with_context(|| format!("connecting to {}", path.display()))?;
    let event_loop = EventLoop::<UserEvent>::with_user_event().build()?;
    let clipboard = match (&options.lab_socket, &options.machine, options.clipboard) {
        (Some(socket), Some(machine), true) => {
            Some(Worker::start(LabClipboard::new(socket, machine.clone()))?)
        }
        _ => None,
    };
    let (connected_tx, connected) = std::sync::mpsc::channel();
    let reader = control.try_clone()?;
    let control_proxy = event_loop.create_proxy();
    std::thread::Builder::new()
        .name("viewer-app-control".into())
        .spawn(move || read_control(reader, control_proxy, connected))?;
    let proxy = event_loop.create_proxy();
    let mut connected_tx = Some(connected_tx);
    let _connection = Connection::start_with(
        options.display.clone(),
        AppCore::capabilities(),
        move |event| {
            let first = matches!(event, Event::Connected(..));
            let sent = proxy.send_event(UserEvent::Display(event)).is_ok();
            // The Connected event is queued before the reader lets the
            // first record through, so the core exists when it arrives.
            if first && let Some(tx) = connected_tx.take() {
                let _ = tx.send(());
            }
            sent
        },
    )?;
    let mut app = App {
        machine: options.machine.clone().unwrap_or_else(|| "vmlab-hv".into()),
        core: None,
        generation: 0,
        control,
        windows: BTreeMap::new(),
        ids: BTreeMap::new(),
        cursor: None,
        clipboard,
        exit: None,
        compose: event_loop.is_wayland(),
        drawn_in: BTreeMap::new(),
    };
    event_loop.run_app(&mut app)?;
    app.exit.unwrap_or(Ok(0))
}
