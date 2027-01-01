//! winit event loop. Display reads and clipboard calls never run in its input handlers.

use crate::{
    Core, Options,
    clipboard::Worker,
    connection::{Connection, Event, X11Queue},
    draw::{Renderer, Way},
    grab::KeyboardGrab,
    menu::{Choice, Menu, strokes},
    render::TooLarge,
    sound::{Microphone, Sound},
};
use anyhow::{Context, Result};
use std::net::Shutdown;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use vmlab_hv_display::{Message, Packet, SurfaceKind};
use winit::{
    application::ApplicationHandler,
    event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::{KeyCode, PhysicalKey},
    platform::{
        scancode::PhysicalKeyExtScancode,
        wayland::{EventLoopExtWayland, WindowAttributesExtWayland},
        x11::EventLoopBuilderExtX11,
    },
    window::{Icon, Window, WindowId},
};

struct App {
    way: Way,
    queue: Arc<Mutex<X11Queue>>,
    ready: bool,
    options: Options,
    connection: Connection,
    core: Option<Core>,
    // Renderer, keyboard grab, and all borrowed display handles die before the window.
    renderer: Option<Renderer>,
    keyboard: Option<KeyboardGrab>,
    /// What the grab said last.
    holds: bool,
    window: Option<Window>,
    clipboard: Option<Worker>,
    sound: Option<Sound>,
    /// What the title says about the microphone.
    microphone: Microphone,
    error: Option<anyhow::Error>,
    pointer: (f64, f64),
    pointer_inside: bool,
    fallback_cursor: crate::Cursor,
    wheel: f64,
    /// The menu with the keys that the desktop keeps. It takes the pointer.
    menu: Option<Menu>,
    last_title: String,
    shown_frame: bool,
    generation: u64,
    pending_releases: Vec<Message>,
    /// The surface last refused as too large, so the refusal is said once.
    too_large: Option<TooLarge>,
}

/// What the shell does when a guest frame fails to render.
#[derive(Debug, PartialEq, Eq)]
enum FrameFailure {
    /// The device cannot hold the surface: say so and keep the window open.
    Unshowable(TooLarge),
    /// The dma-buf could not be imported: ask the server for shared memory.
    CpuCopy,
    /// Anything else ends the viewer.
    Fatal,
}

fn frame_failure(kind: SurfaceKind, error: &anyhow::Error) -> FrameFailure {
    if let Some(too_large) = error.downcast_ref::<TooLarge>() {
        FrameFailure::Unshowable(*too_large)
    } else if kind == SurfaceKind::Dmabuf {
        FrameFailure::CpuCopy
    } else {
        FrameFailure::Fatal
    }
}

// A click enables guest input even when the desktop keeps its shortcuts.
fn enable_keyboard(
    input: &mut crate::input::Input,
    grab: Result<KeyboardGrab>,
) -> Option<KeyboardGrab> {
    input.grab();
    match grab {
        Ok(keyboard) => Some(keyboard),
        Err(error) => {
            eprintln!("forwarding focused keys without a host grab: {error:#}");
            None
        }
    }
}

impl App {
    fn fail(&mut self, event_loop: &ActiveEventLoop, result: Result<()>) {
        if let Err(error) = result {
            if self.window.is_some() && error.chain().any(|error| error.is::<std::io::Error>()) {
                if self.core.is_some() {
                    eprintln!("display connection failed; waiting to reconnect: {error:#}");
                }
                self.disconnected();
                return;
            }
            self.error = Some(error);
            event_loop.exit();
        }
    }

    fn disconnected(&mut self) {
        let Some(mut core) = self.core.take() else {
            return;
        };
        let _ = core.client.stream().shutdown(Shutdown::Both);
        self.pending_releases.extend(core.input.focus_lost());
        self.keyboard.take();
        self.shown_frame = false;
        self.set_menu(None);
        self.wheel = 0.;
        if let Some(clipboard) = &self.clipboard {
            clipboard.focus(false);
        }
        if let Some(renderer) = &mut self.renderer {
            renderer.reset_display();
        }
        self.update_cursor();
        self.title();
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    fn title(&mut self) {
        let leds = self.core.as_ref().map_or(0, |core| core.leds);
        let locks = [
            if leds & 2 != 0 { "Num" } else { "" },
            if leds & 4 != 0 { "Caps" } else { "" },
            if leds & 1 != 0 { "Scroll" } else { "" },
        ]
        .join(" ");
        let title = format!(
            "{}{} - {} - release {chord}, menu {chord}+right click - {}",
            self.microphone.title(),
            self.options.machine.as_deref().unwrap_or("vmlab-hv"),
            if !self.shown_frame {
                "waiting for display"
            } else if self.keyboard.is_some() && self.holds {
                "keyboard grabbed"
            } else if self.core.as_ref().is_some_and(|core| core.input.grabbed) {
                "keyboard active (host shortcuts enabled)"
            } else {
                "click to grab keyboard"
            },
            locks.trim(),
            chord = self.options.release_chord,
        );
        if title != self.last_title {
            if let Some(window) = &self.window {
                window.set_title(&title);
            }
            self.last_title = title;
        }
    }

    fn ungrab(&mut self) -> Result<()> {
        let messages = self
            .core
            .as_mut()
            .map(|core| core.input.release())
            .unwrap_or_default();
        self.keyboard.take();
        self.update_cursor();
        self.title();
        if let Some(core) = &self.core {
            core.send(messages)?;
        }
        Ok(())
    }

    fn grab(&mut self) -> Result<()> {
        let Some(core) = &mut self.core else {
            return Ok(());
        };
        if !core.input.can_grab() {
            return Ok(());
        }
        let window = self.window.as_ref().context("window not ready")?;
        let grab = match self.options.wslg {
            // X11 would say yes there, and Windows takes its keys all the same.
            true => Err(anyhow::anyhow!("Windows keeps its own shortcuts")),
            false => KeyboardGrab::new(window),
        };
        self.keyboard = enable_keyboard(&mut core.input, grab);
        self.holds = self.keyboard.as_mut().is_some_and(KeyboardGrab::holds);
        self.update_cursor();
        self.title();
        Ok(())
    }

    fn update_cursor(&mut self) {
        let _ = self.position_fallback();
        if let Some(window) = &self.window {
            window.set_cursor_visible(
                self.menu.is_some()
                    || self
                        .core
                        .as_ref()
                        .is_none_or(|core| core.host_cursor_visible(self.pointer_inside)),
            );
        }
    }

    fn set_menu(&mut self, menu: Option<Menu>) {
        if self.menu == menu {
            return;
        }
        if let Some(renderer) = &mut self.renderer {
            renderer.set_overlay(menu.as_ref().map(Menu::picture));
        }
        self.menu = menu;
        self.update_cursor();
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    /// The release chord with a right click opens the menu. While it is open, the guest
    /// gets nothing of the mouse, and the end of a left click chooses or closes.
    fn menu_event(&mut self, event: &WindowEvent) -> Result<bool> {
        let Some(menu) = &mut self.menu else {
            let is_asked = matches!(
                event,
                WindowEvent::MouseInput {
                    state: ElementState::Pressed,
                    button: MouseButton::Right,
                    ..
                }
            ) && self.pointer_inside
                && self
                    .core
                    .as_ref()
                    .is_some_and(|core| core.input.is_chord_held() && core.input.buttons == 0);
            if is_asked && let Some(window) = &self.window {
                let size = window.inner_size();
                let menu = Menu::open(
                    self.pointer,
                    (size.width, size.height),
                    window.scale_factor(),
                    self.microphone.is_on(),
                );
                self.set_menu(Some(menu));
            }
            return Ok(is_asked);
        };
        match event {
            WindowEvent::CursorMoved { position, .. } => {
                self.pointer = (position.x, position.y);
                let mut menu = menu.clone();
                if menu.moved(self.pointer) {
                    self.set_menu(Some(menu));
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Left,
                ..
            } => {
                let choice = menu.choice();
                self.set_menu(None);
                match (choice, &self.core, &self.sound) {
                    (Some(Choice::Keys(keys)), Some(core), _) => core.send(strokes(keys))?,
                    (Some(Choice::Microphone(on)), _, Some(sound)) => sound.set_microphone(on),
                    _ => {}
                }
            }
            WindowEvent::MouseInput { .. } | WindowEvent::MouseWheel { .. } => {}
            WindowEvent::KeyboardInput { event, .. } => {
                if event.physical_key == PhysicalKey::Code(KeyCode::Escape) {
                    self.set_menu(None);
                }
                return Ok(false);
            }
            WindowEvent::Focused(false) | WindowEvent::Resized(_) => {
                self.set_menu(None);
                return Ok(false);
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn display(&mut self, packet: Packet, present: bool) -> Result<()> {
        let skipped = !present && matches!(packet.message, Message::FrameReady { .. });
        let frame = self
            .core
            .as_mut()
            .context("display not connected")?
            .receive_for_display(packet, present)?;
        if skipped {
            return Ok(());
        }
        self.update_cursor();
        let core = self.core.as_ref().context("display not connected")?;
        if let (Some(window), Some(renderer)) = (&self.window, &mut self.renderer) {
            if let Some(frame) = frame {
                let surface = core
                    .surfaces
                    .get(&frame.surface)
                    .context("missing surface")?;
                let cursor = if core.use_fallback_cursor() {
                    &self.fallback_cursor
                } else {
                    &core.cursor
                };
                let result = renderer
                    .present(window, Some(surface), Some(&frame), cursor)
                    .map_err(|error| (frame_failure(surface.kind, &error), error));
                // Remember the failure before even the release can lose the socket.
                if matches!(result, Err((FrameFailure::CpuCopy, _))) {
                    self.connection.prefer_shm();
                }
                // present waits for GPU completion before returning. Failed imports never submit.
                core.release(&frame)?;
                match result {
                    Ok(()) => {
                        self.shown_frame = true;
                        self.too_large = None;
                    }
                    Err((failure, error)) => match failure {
                        FrameFailure::Unshowable(too_large) => {
                            if self.too_large != Some(too_large) {
                                eprintln!("{too_large}");
                                self.too_large = Some(too_large);
                            }
                            window.request_redraw();
                        }
                        FrameFailure::CpuCopy => {
                            eprintln!(
                                "dma-buf import/presentation failed; requesting shared memory: {error:#}"
                            );
                            core.client.cpu_copy(frame.surface)?;
                        }
                        FrameFailure::Fatal => return Err(error),
                    },
                }
            } else {
                window.request_redraw();
            }
        } else if let Some(frame) = frame {
            core.release(&frame)?;
        }
        self.title();
        Ok(())
    }

    fn window_event(&mut self, event: WindowEvent) -> Result<()> {
        if self.core.is_none()
            && matches!(
                event,
                WindowEvent::KeyboardInput { .. }
                    | WindowEvent::MouseInput { .. }
                    | WindowEvent::MouseWheel { .. }
            )
        {
            return Ok(());
        }
        if self.menu_event(&event)? {
            return Ok(());
        }
        match event {
            WindowEvent::Resized(size) => {
                if let Some(core) = &mut self.core {
                    core.resize(Instant::now(), size.width, size.height);
                }
                if let Some(renderer) = &mut self.renderer {
                    renderer.resize();
                }
                self.update_cursor();
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            WindowEvent::Focused(focused) => {
                if let Some(clipboard) = &self.clipboard {
                    clipboard.focus(focused && self.core.is_some());
                }
                if !focused {
                    let messages = self
                        .core
                        .as_mut()
                        .map(|core| core.input.focus_lost())
                        .unwrap_or_default();
                    self.ungrab()?;
                    if let Some(core) = &self.core {
                        core.send(messages)?;
                    }
                }
            }
            WindowEvent::Occluded(occluded) => {
                if let Some(renderer) = &mut self.renderer {
                    renderer.occluded(occluded);
                }
                if !occluded && let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if let Some(code) = event.physical_key.to_scancode() {
                    let core = self.core.as_mut().context("display not connected")?;
                    let was_grabbed = core.input.grabbed;
                    let messages = core.input.key(code, event.state == ElementState::Pressed);
                    if was_grabbed && !core.input.grabbed {
                        self.ungrab()?;
                    }
                    self.core
                        .as_ref()
                        .context("display not connected")?
                        .send(messages)?;
                }
            }
            WindowEvent::MouseInput { state, button, .. } if self.pointer_inside => {
                if state == ElementState::Pressed
                    && button == MouseButton::Left
                    && self.pointer_inside
                    && self.core.as_ref().is_some_and(|core| !core.input.grabbed)
                    && let Err(error) = self.grab()
                {
                    eprintln!("input grab failed: {error:#}");
                }
                let bit = match button {
                    MouseButton::Left => 1,
                    MouseButton::Right => 4,
                    MouseButton::Middle => 2,
                    MouseButton::Back => 8,
                    MouseButton::Forward => 16,
                    _ => 0,
                };
                self.send_pointer()?;
                let core = self.core.as_mut().context("display not connected")?;
                let messages = core.input.button(bit, state == ElementState::Pressed);
                core.send(messages)?;
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.pointer = (position.x, position.y);
                self.send_pointer()?;
            }
            WindowEvent::CursorEntered { .. } => {
                self.pointer_inside = true;
                self.fallback_cursor.visible = true;
                self.update_cursor();
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            WindowEvent::CursorLeft { .. } => {
                self.pointer_inside = false;
                self.fallback_cursor.visible = false;
                self.ungrab()?;
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            WindowEvent::MouseWheel { delta, .. } if self.pointer_inside => {
                self.wheel += match delta {
                    MouseScrollDelta::LineDelta(_, y) => y as f64,
                    MouseScrollDelta::PixelDelta(p) => p.y / 40.,
                };
                let steps = self.wheel.trunc() as i32;
                self.wheel -= steps as f64;
                if steps != 0 {
                    self.core
                        .as_ref()
                        .context("display not connected")?
                        .send([Message::Scroll { dx: 0, dy: -steps }])?;
                }
            }
            WindowEvent::RedrawRequested => {
                if let (Some(window), Some(renderer)) = (&self.window, &mut self.renderer) {
                    let empty = crate::Cursor::default();
                    let cursor = if self
                        .core
                        .as_ref()
                        .is_some_and(|core| core.use_fallback_cursor())
                    {
                        &self.fallback_cursor
                    } else {
                        self.core.as_ref().map_or(&empty, |core| &core.cursor)
                    };
                    let surface = self.core.as_ref().and_then(|core| {
                        let frame = core.current.as_ref()?;
                        core.surfaces.get(&frame.surface)
                    });
                    renderer.present(window, surface, None, cursor)?;
                }
            }
            _ => {}
        }
        self.title();
        Ok(())
    }

    fn position_fallback(&mut self) -> Option<Message> {
        let core = self.core.as_ref()?;
        let frame = core.current.as_ref()?;
        let surface = core.surfaces.get(&frame.surface)?;
        let size = self.window.as_ref()?.inner_size();
        let message = crate::input::pointer(
            self.pointer,
            (size.width, size.height),
            (surface.width, surface.height),
        )?;
        if let Message::PointerAbs { x, y, .. } = &message {
            self.fallback_cursor.x = *x as i32;
            self.fallback_cursor.y = *y as i32;
        }
        Some(message)
    }

    fn send_pointer(&mut self) -> Result<()> {
        if self.pointer_inside
            && let Some(message) = self.position_fallback()
        {
            if self
                .core
                .as_ref()
                .is_some_and(|core| core.use_fallback_cursor())
                && let Some(window) = &self.window
            {
                window.request_redraw();
            }
            self.core
                .as_ref()
                .context("display not connected")?
                .send([message])?;
        }
        Ok(())
    }
}

impl App {
    fn handle(&mut self, event_loop: &ActiveEventLoop, event: Event, present: bool) {
        let result = match event {
            Event::Packet(generation, packet, _ticket)
                if generation == self.generation && self.core.is_some() =>
            {
                self.display(packet, present)
            }
            Event::Connected(generation, client) => (|| -> Result<()> {
                if let Some(renderer) = &mut self.renderer {
                    renderer.reset_display();
                }
                self.core = Some(Core::new(client, &self.options.release_chord)?);
                let core = self.core.as_mut().context("display not connected")?;
                self.generation = generation;
                core.send(self.pending_releases.iter().cloned())?;
                self.pending_releases.clear();
                if let Some(window) = &self.window {
                    let size = window.inner_size();
                    core.resize(Instant::now(), size.width, size.height);
                    if let Some(clipboard) = &self.clipboard {
                        clipboard.focus(window.has_focus());
                    }
                }
                self.update_cursor();
                self.title();
                Ok(())
            })(),
            Event::Disconnected(generation, error) if generation == self.generation => {
                if self.core.is_some() {
                    eprintln!("display disconnected; waiting to reconnect: {error}");
                }
                self.disconnected();
                Ok(())
            }
            Event::Gone => {
                event_loop.exit();
                Ok(())
            }
            Event::Failed(error) => {
                self.error = Some(error.into());
                event_loop.exit();
                Ok(())
            }
            _ => Ok(()),
        };
        self.fail(event_loop, result);
    }
}

impl ApplicationHandler<Option<Event>> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let result = (|| -> Result<()> {
            let window = event_loop.create_window(
                Window::default_attributes()
                    // winit shares this name with X11's WM_CLASS. Wayland uses
                    // the desktop entry because winit 0.30 ignores window icons there.
                    .with_name("dev.vmlab.viewer", "dev.vmlab.viewer")
                    .with_window_icon(Some(Icon::from_rgba(
                        include_bytes!("../assets/icon.rgba").to_vec(),
                        64,
                        64,
                    )?))
                    .with_title("vmlab-hv-viewer")
                    .with_inner_size(winit::dpi::PhysicalSize::new(1024, 768)),
            )?;
            let renderer = Renderer::new(&window, !self.options.shm, self.way)?;
            if !renderer.dmabuf() && !self.options.shm {
                // The client initially requests dma-buf. CpuCopy is sent after the first
                // configure/frame when Vulkan cannot import; negotiation uses --shm on WSLg.
                eprintln!(
                    "Vulkan dma-buf extensions unavailable; using shared memory when configured"
                );
            }
            self.renderer = Some(renderer);
            self.window = Some(window);
            self.title();
            Ok(())
        })();
        self.fail(event_loop, result);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: Option<Event>) {
        if let Some(event) = event {
            self.handle(event_loop, event, true);
        } else {
            self.ready = true;
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        if matches!(event, WindowEvent::CloseRequested) {
            event_loop.exit();
            return;
        }
        let result = self.window_event(event);
        self.fail(event_loop, result);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.ready {
            for (event, present) in X11Queue::batch(&self.queue, None) {
                self.handle(event_loop, event, present);
            }
            self.ready = X11Queue::finish(&self.queue);
        }
        if let Some(core) = &mut self.core {
            let result = core.tick(Instant::now()).map_err(Into::into);
            self.fail(event_loop, result);
        }
        let holds = self.keyboard.as_mut().is_some_and(KeyboardGrab::holds);
        let microphone = self.sound.as_ref().map(Sound::microphone);
        let microphone = microphone.unwrap_or_default();
        let is_other = std::mem::replace(&mut self.microphone, microphone) != microphone;
        if std::mem::replace(&mut self.holds, holds) != holds || is_other {
            self.title();
        }
        event_loop.set_control_flow(if self.ready {
            ControlFlow::Poll
        } else {
            ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(10))
        });
    }
}

pub fn run(mut options: Options) -> Result<()> {
    let way = Way::find(&options)?;
    options.shm |= way == Way::X11;
    let mut builder = EventLoop::<Option<Event>>::with_user_event();
    if way.needs_x11() {
        builder.with_x11();
    }
    let event_loop = builder.build()?;
    let clipboard = Worker::start(&options)?;
    let sound = options.sound.as_deref().map(|path| {
        let machine = options.machine.as_deref().unwrap_or("vmlab-hv");
        Sound::start(path, machine)
    });
    let proxy = event_loop.create_proxy();
    let wayland = event_loop.is_wayland();
    let queue = Arc::new(Mutex::new(X11Queue::default()));
    let reader = queue.clone();
    let connection = Connection::start(options.display.clone(), options.shm, move |event| {
        if wayland {
            proxy.send_event(Some(event)).is_ok()
        } else {
            !reader.lock().unwrap().push(event) || proxy.send_event(None).is_ok()
        }
    })?;
    let mut app = App {
        way,
        queue,
        ready: false,
        options,
        connection,
        core: None,
        renderer: None,
        keyboard: None,
        holds: false,
        window: None,
        clipboard,
        sound: sound.transpose()?,
        microphone: Microphone::default(),
        error: None,
        pointer: (0., 0.),
        pointer_inside: false,
        fallback_cursor: crate::Cursor {
            visible: false,
            ..crate::Cursor::fallback()
        },
        wheel: 0.,
        menu: None,
        last_title: String::new(),
        shown_frame: false,
        generation: 0,
        pending_releases: Vec::new(),
        too_large: None,
    };
    let result = event_loop.run_app(&mut app);
    let _ = app.ungrab();
    result?;
    if let Some(error) = app.error.take() {
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_host_grab_still_forwards_until_release_or_focus_loss() {
        let mut input = crate::input::Input::new("ctrl+alt").unwrap();
        for lose_focus in [false, true] {
            assert!(input.key(30, true).is_empty());
            input.key(30, false);
            let grab = enable_keyboard(&mut input, Err(anyhow::anyhow!("no inhibitor")));
            assert!(grab.is_none());
            assert_eq!(
                input.key(30, true),
                [Message::Key {
                    qcode: "a".into(),
                    down: true,
                }]
            );
            let released = if lose_focus {
                input.focus_lost()
            } else {
                input.key(29, true);
                input.key(56, true)
            };
            assert!(released.contains(&Message::Key {
                qcode: "a".into(),
                down: false,
            }));
            assert!(!input.grabbed);
            input.key(29, false);
            input.key(56, false);
        }
    }

    #[test]
    fn a_surface_too_large_for_the_gpu_keeps_the_viewer_open() {
        let too_large = TooLarge {
            width: 16384,
            height: 2160,
            limit: 8192,
        };
        for kind in [SurfaceKind::Shm, SurfaceKind::Dmabuf] {
            assert_eq!(
                frame_failure(kind, &anyhow::Error::from(too_large)),
                FrameFailure::Unshowable(too_large)
            );
        }
        let other = anyhow::anyhow!("device lost");
        assert_eq!(
            frame_failure(SurfaceKind::Dmabuf, &other),
            FrameFailure::CpuCopy
        );
        assert_eq!(frame_failure(SurfaceKind::Shm, &other), FrameFailure::Fatal);
    }
}
