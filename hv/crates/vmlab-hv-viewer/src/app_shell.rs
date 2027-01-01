//! App mode's winit event loop (W7 to W11): one host window per guest window
//! of the app session, no keyboard grab, the window cursor as the host's own.
//! P2 (AC9): a host resize asks the guest for the size (W9), and a popup is a
//! borderless override-redirect window placed against its root on X11, and
//! drawn into its root's host window on Wayland, where a client cannot place
//! a window (U8).
//! The state and every decision are in `app.rs`; this file only moves
//! events between winit, the display connection and the app channel.
//!
//! AC10: each host window is sized by its guest window's DPI and the host's
//! scale (`app::host_size`), and follows a change of either. A file dropped
//! on a host window (X11 hosts: winit has no drag and drop on Wayland) is
//! copied into the guest's drop folder by the `dropfiles` thread and then
//! dropped on the guest window, at the centre of the window, because winit
//! gives no position for a drop.

use crate::{
    Options,
    app::{AppCore, AppEvent, AppRequest, Change, DropPlan, HostCursor, Received, RecordDecoder},
    clipboard::Worker,
    connection::{Connection, Event, X11Queue},
    draw::{Renderer, Way},
    dropfiles::Pusher,
};
use anyhow::{Context, Result, anyhow};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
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
        x11::EventLoopBuilderExtX11,
    },
    window::{CustomCursor, Icon, Window, WindowId},
};

enum UserEvent {
    Display(Event),
    DisplayReady,
    App(AppEvent),
    AppClosed(String),
    /// The files of a drop are in the guest, or failed to get there.
    Pushed(DropPlan, Result<(), String>),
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
    way: Way,
    queue: Arc<Mutex<X11Queue>>,
    ready: bool,
    connected: Option<mpsc::Sender<()>>,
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
    /// Copies dropped files into the guest; `None` without a lab socket.
    pusher: Option<Pusher>,
    /// Files dropped on each host window since the last turn of the loop:
    /// winit names one file per event.
    dropped: BTreeMap<u64, Vec<PathBuf>>,
    exit: Option<Result<i32>>,
    /// Popups are drawn into their root's host window (Wayland, U8).
    compose: bool,
    /// The root each drawn-in popup is shown in, to repaint it when the
    /// popup closes.
    drawn_in: BTreeMap<u64, u64>,
}

impl App {
    /// The physical size the host window of `id` should have (AC10).
    fn wanted_size(&self, id: u64) -> Option<PhysicalSize<u32>> {
        let (core, host) = (self.core.as_ref()?, self.windows.get(&id)?);
        let (width, height) = core.host_size(id, host.window.scale_factor())?;
        Some(PhysicalSize::new(width, height))
    }

    /// Ask for the wanted size when the host window has another.
    fn fit(&self, id: u64) {
        if let (Some(wanted), Some(host)) = (self.wanted_size(id), self.windows.get(&id))
            && host.window.inner_size() != wanted
        {
            let _ = host.window.request_inner_size(wanted);
        }
    }

    /// Plan the drops of this turn and hand them to the copying thread.
    fn drop_files(&mut self) -> Result<()> {
        for (id, files) in std::mem::take(&mut self.dropped) {
            let Some(host) = self.windows.get(&id) else {
                continue;
            };
            let size = host.window.inner_size();
            let centre = (f64::from(size.width) / 2., f64::from(size.height) / 2.);
            let Some(pusher) = &self.pusher else {
                eprintln!("vmlab-hv-viewer: a drop needs --lab-socket and --machine");
                continue;
            };
            let Some(core) = self.core.as_mut() else {
                continue;
            };
            match core.plan_drop(id, &files, centre, (size.width, size.height)) {
                Ok(plan) => pusher.send(plan)?,
                Err(why) => eprintln!("vmlab-hv-viewer: drop not taken: {}", printable(&why)),
            }
        }
        Ok(())
    }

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
                // A new DPI (the guest window moved to another monitor), unless
                // the host window waits for a size it asked (W9).
                if self
                    .core
                    .as_mut()
                    .is_some_and(|core| core.follow(id, Instant::now()))
                {
                    self.fit(id);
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
        // W9: the size of the guest window, resizable when the guest window
        // is; AC10: at the host's scale. The primary monitor's scale is a
        // first guess (Wayland names none); `fit` corrects it once the window
        // has its own.
        let scale = event_loop
            .primary_monitor()
            .map_or(1., |monitor| monitor.scale_factor());
        let (width, height) =
            crate::app::host_size(entry.width.max(1), entry.height.max(1), entry.dpi, scale);
        let mut attributes = Window::default_attributes()
            .with_name("dev.vmlab.viewer", "dev.vmlab.viewer")
            .with_window_icon(Some(Icon::from_rgba(
                include_bytes!("../assets/icon.rgba").to_vec(),
                64,
                64,
            )?))
            .with_title(&title)
            .with_resizable(entry.resizable)
            .with_inner_size(PhysicalSize::new(width, height));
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
        let renderer = Renderer::new(&window, false, self.way)?;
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
        self.fit(id);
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
        let core = self.core.as_ref()?;
        let (dx, dy) = core.offset(id)?;
        let host = self.windows.get(&root)?;
        let at = host.window.inner_position().ok()?;
        // Guest pixels to host pixels at the root's DPI and scale (AC10).
        let factor =
            crate::app::host_factor(core.windows.get(&root)?.dpi, host.window.scale_factor());
        let scaled = |d: i32| (f64::from(d) * factor).round() as i32;
        Some(PhysicalPosition::new(at.x + scaled(dx), at.y + scaled(dy)))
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

    fn display(&mut self, event_loop: &ActiveEventLoop, event: Event, present: bool) -> Result<()> {
        match event {
            Event::Connected(generation, client) => {
                self.generation = generation;
                match &mut self.core {
                    Some(core) => core.reconnect(client)?,
                    None => self.core = Some(AppCore::new(client)?),
                }
                // X11 handles this batch after winit's user events. Let the
                // control reader send its first record only once the core exists.
                if let Some(tx) = self.connected.take() {
                    let _ = tx.send(());
                }
            }
            Event::Packet(generation, packet, _ticket) if generation == self.generation => {
                let Some(core) = &mut self.core else {
                    return Ok(());
                };
                match core.receive_for_display(packet, present)? {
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
        // W9: the host window follows the guest window's size at the host's
        // scale (AC10), unless it waits for the guest to take a size the
        // host asked (U7).
        if core.follow(id, now) {
            self.fit(id);
        }
        let core = self.core.as_ref().context("display not connected")?;
        let has_popups = self.compose && !core.popups_of(id).is_empty();
        let (Some(entry), Some(host)) = (core.windows.get(&id), self.windows.get_mut(&id)) else {
            return Ok(());
        };
        let surface = entry.surface().context("missing surface")?;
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
                    let requests =
                        self.core()?
                            .key(id, code, event.state == ElementState::Pressed, now)?;
                    self.request(requests)?;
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
            WindowEvent::ScaleFactorChanged {
                scale_factor,
                mut inner_size_writer,
            } => {
                // AC10: the host window moved to a monitor of another scale.
                if let Some((width, height)) = self.core()?.host_size(id, scale_factor) {
                    let _ = inner_size_writer.request_inner_size(PhysicalSize::new(width, height));
                }
            }
            WindowEvent::DroppedFile(path) => {
                self.dropped.entry(id).or_default().push(path);
            }
            WindowEvent::Resized(size) => {
                if let Some(host) = self.windows.get_mut(&id) {
                    host.renderer.resize();
                    host.window.request_redraw();
                }
                let scale = self
                    .windows
                    .get(&id)
                    .map_or(1., |host| host.window.scale_factor());
                let requests = self
                    .core()?
                    .resized(id, (size.width, size.height), scale, now);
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
                    let entry = self.core.as_ref().and_then(|core| core.windows.get(&id));
                    host.renderer.present(
                        &host.window,
                        entry.and_then(|entry| entry.surface()),
                        None,
                        &crate::Cursor::default(),
                    )?;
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
            UserEvent::Display(event) => self.display(event_loop, event, true),
            UserEvent::DisplayReady => {
                self.ready = true;
                Ok(())
            }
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
            UserEvent::Pushed(plan, outcome) => match outcome {
                Ok(()) => self.request(vec![plan.request()]),
                Err(why) => {
                    eprintln!("vmlab-hv-viewer: drop not taken: {}", printable(&why));
                    Ok(())
                }
            },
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
        if self.ready {
            let batch = X11Queue::batch(&self.queue, self.core.as_ref());
            for (event, present) in batch {
                if let Err(error) = self.display(event_loop, event, present) {
                    self.finish(event_loop, Err(error));
                    return;
                }
            }
            self.ready = X11Queue::finish(&self.queue);
        }
        if let Err(error) = self.drop_files() {
            self.finish(event_loop, Err(error));
        }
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
        for id in settled {
            self.fit(id);
        }
        if let Err(error) = self.request(requests) {
            failed.get_or_insert(error);
        }
        if let Some(error) = failed {
            self.finish(event_loop, Err(error));
        }
        event_loop.set_control_flow(match self.core.as_ref().and_then(AppCore::deadline) {
            _ if self.ready => ControlFlow::Poll,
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
    let way = Way::find(&options)?;
    let mut builder = EventLoop::<UserEvent>::with_user_event();
    if way.needs_x11() {
        builder.with_x11();
    }
    let event_loop = builder.build()?;
    let clipboard = Worker::start(&options)?;
    let pusher = match (&options.lab_socket, &options.machine) {
        (Some(socket), Some(machine)) => {
            let proxy = event_loop.create_proxy();
            Some(Pusher::start(
                socket.clone(),
                machine.clone(),
                move |plan, outcome| {
                    let _ = proxy.send_event(UserEvent::Pushed(plan, outcome));
                },
            )?)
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
    let wayland = event_loop.is_wayland();
    let queue = Arc::new(Mutex::new(X11Queue::default()));
    let display_queue = queue.clone();
    let _connection = Connection::start_with(
        options.display.clone(),
        AppCore::capabilities(),
        move |event| {
            if wayland {
                proxy.send_event(UserEvent::Display(event)).is_ok()
            } else {
                !display_queue.lock().unwrap().push(event)
                    || proxy.send_event(UserEvent::DisplayReady).is_ok()
            }
        },
    )?;
    let mut app = App {
        way,
        queue,
        ready: false,
        connected: Some(connected_tx),
        machine: options.machine.clone().unwrap_or_else(|| "vmlab-hv".into()),
        core: None,
        generation: 0,
        control,
        windows: BTreeMap::new(),
        ids: BTreeMap::new(),
        cursor: None,
        clipboard,
        pusher,
        dropped: BTreeMap::new(),
        exit: None,
        compose: wayland,
        drawn_in: BTreeMap::new(),
    };
    event_loop.run_app(&mut app)?;
    app.exit.unwrap_or(Ok(0))
}
