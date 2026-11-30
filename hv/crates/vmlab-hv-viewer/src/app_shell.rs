//! App mode's winit event loop (W7 to W11): one host window per guest window
//! of the app session, no keyboard grab, the window cursor as the host's own.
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
    clipboard::{LabClipboard, Worker},
    connection::{Connection, Event},
    dropfiles::Pusher,
    render::Renderer,
};
use anyhow::{Context, Result, anyhow};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Instant;
use vmlab_hv_display::Rect;
use winit::{
    application::ApplicationHandler,
    dpi::PhysicalSize,
    event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    platform::{scancode::PhysicalKeyExtScancode, wayland::WindowAttributesExtWayland},
    window::{CustomCursor, Icon, Window, WindowId},
};

enum UserEvent {
    Display(Event),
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
            Change::Closed(id) => self.close(id),
            Change::Changed(id) => {
                // A new DPI (the guest window moved to another monitor).
                self.fit(id);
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
                host.window.set_minimized(entry.minimized);
                // A change of `suspended` repaints the whole picture.
                if let (Some(frame), Some(surface)) = (&entry.current, entry.surface()) {
                    let dimmed = entry.dimmed_view();
                    let mut frame = frame.clone();
                    frame.damage = vec![Rect {
                        x: 0,
                        y: 0,
                        width: surface.width,
                        height: surface.height,
                    }];
                    host.renderer.present(
                        &host.window,
                        Some(dimmed.as_ref().unwrap_or(surface)),
                        Some(&frame),
                        &crate::Cursor::default(),
                    )?;
                }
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
        let Some(entry) = self.core.as_ref().and_then(|core| core.windows.get(&id)) else {
            return Ok(());
        };
        let title = entry.host_title(&self.machine);
        // W9: the size of the guest window, not resizable from the host;
        // AC10: at the host's scale. The primary monitor's scale is a first
        // guess (Wayland names none); `fit` corrects it once the window has
        // its own.
        let scale = event_loop
            .primary_monitor()
            .map_or(1., |monitor| monitor.scale_factor());
        let (width, height) = crate::app::host_size(
            entry.width.max(1),
            entry.height.max(1),
            entry.dpi,
            scale,
        );
        let window = event_loop.create_window(
            Window::default_attributes()
                .with_name("dev.vmlab.viewer", "dev.vmlab.viewer")
                .with_window_icon(Some(Icon::from_rgba(
                    include_bytes!("../assets/icon.rgba").to_vec(),
                    64,
                    64,
                )?))
                .with_title(&title)
                .with_resizable(false)
                .with_inner_size(PhysicalSize::new(width, height)),
        )?;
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
        self.fit(id);
        Ok(())
    }

    fn close(&mut self, id: u64) {
        if let Some(host) = self.windows.remove(&id) {
            self.ids.remove(&host.window.id());
        }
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
                    Received::Gone(id) => self.close(id),
                    Received::Frame(id, frame) => {
                        self.fit(id);
                        let core = self.core.as_ref().context("display not connected")?;
                        let result = match (core.windows.get(&id), self.windows.get_mut(&id)) {
                            (Some(entry), Some(host)) => {
                                let surface = entry.surface().context("missing surface")?;
                                let dimmed = entry.dimmed_view();
                                let mut frame = frame.clone();
                                if dimmed.is_some() {
                                    frame.damage = vec![Rect {
                                        x: 0,
                                        y: 0,
                                        width: surface.width,
                                        height: surface.height,
                                    }];
                                }
                                // present waits for the GPU before it returns.
                                host.renderer.present(
                                    &host.window,
                                    Some(dimmed.as_ref().unwrap_or(surface)),
                                    Some(&frame),
                                    &crate::Cursor::default(),
                                )
                            }
                            _ => Ok(()),
                        };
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
            WindowEvent::Resized(_) => {
                if let Some(host) = self.windows.get_mut(&id) {
                    host.renderer.resize();
                    host.window.request_redraw();
                }
            }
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
        if let Err(error) = self.drop_files() {
            self.finish(event_loop, Err(error));
        }
        let now = Instant::now();
        if let Some(core) = &mut self.core
            && let Err(error) = core.tick(now)
        {
            self.finish(event_loop, Err(error.into()));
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
        pusher,
        dropped: BTreeMap::new(),
        exit: None,
    };
    event_loop.run_app(&mut app)?;
    app.exit.unwrap_or(Ok(0))
}
