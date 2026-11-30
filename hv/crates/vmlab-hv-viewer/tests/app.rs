//! App mode's core against the display server with a fake frame source
//! (apps console P1: the viewer core tests). Several window surfaces, frames
//! to the right one, a close, a size change, pointer positions that carry
//! the window id, the focus hold of B6, and a client that did not subscribe.
//! P2 (AC9): a host resize asked of the guest and the guest's answer
//! followed, and popups placed against their root and drawn into it.
//! No test waits on a clock: the hold runs on instants the test makes, and an
//! absence is shown by the order of what does arrive.

use std::collections::BTreeMap;
use std::io;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};
use vmlab_hv_display::{
    Capabilities, Client, Cursor, DisplayServer, Frame, FrameSource, InputSink, Message, Pixels,
    Rect,
};
use vmlab_hv_viewer::app::{
    AppCore, AppEvent, AppRequest, Change, HOLD, HostCursor, RESIZE_EVERY, Received, SETTLE,
};

struct Source(Mutex<Frame>);
impl FrameSource for Source {
    fn frame(&self) -> io::Result<Frame> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn readback(&self, frame: &Frame) -> io::Result<Vec<u8>> {
        Ok(vec![0; frame.stride as usize * frame.height as usize])
    }
}

struct Sink(Mutex<mpsc::Sender<Message>>);
impl InputSink for Sink {
    fn input(&self, message: Message) {
        let _ = self.0.lock().unwrap().send(message);
    }
}

fn frame(fill: u8, width: u32, height: u32) -> Frame {
    Frame {
        flags: Default::default(),
        generation: 0,
        width,
        height,
        stride: width * 4,
        drm_fourcc: vmlab_hv_display::protocol::XRGB8888,
        modifier: 0,
        timestamp_ns: u64::from(fill),
        damage: vec![Rect {
            x: 0,
            y: 0,
            width,
            height,
        }],
        pixels: Pixels::Shm(Arc::new(vec![fill; (width * height * 4) as usize])),
    }
}

struct Fixture {
    server: DisplayServer,
    source: Arc<Source>,
    input: mpsc::Receiver<Message>,
    workers: Vec<std::thread::JoinHandle<io::Result<()>>>,
}

impl Fixture {
    /// A server whose console is 100x80.
    fn new() -> Self {
        let source = Arc::new(Source(Mutex::new(frame(1, 100, 80))));
        let (sender, input) = mpsc::channel();
        let server =
            DisplayServer::new(source.clone(), Arc::new(Sink(Mutex::new(sender)))).unwrap();
        Self {
            server,
            source,
            input,
            workers: Vec::new(),
        }
    }

    fn client(&mut self, caps: Capabilities) -> Client {
        let (a, b) = UnixStream::pair().unwrap();
        let serving = self.server.clone();
        self.workers
            .push(std::thread::spawn(move || serving.serve_native(a)));
        Client::from_stream(b, caps).unwrap()
    }

    fn core(&mut self) -> AppCore {
        AppCore::new(Arc::new(self.client(AppCore::capabilities()))).unwrap()
    }

    /// Every input message up to a mark, without it. The core's client sends
    /// the mark after what the test did, so it arrives after it.
    fn input(&self, core: &AppCore) -> Vec<Message> {
        let mark = Message::Scroll { dx: 99, dy: 99 };
        core.client.send(&mark).unwrap();
        let mut seen = Vec::new();
        loop {
            let message = self.input.recv().unwrap();
            if message == mark {
                return seen;
            }
            seen.push(message);
        }
    }

    fn stop(self) {
        self.server.shutdown();
        for worker in self.workers {
            let _ = worker.join().unwrap();
        }
    }
}

fn opened(id: u64, title: &str, width: u32, height: u32) -> AppEvent {
    AppEvent::WindowOpened {
        id,
        pid: Some(4),
        title: title.into(),
        width,
        height,
        parent: None,
        resizable: true,
        popup: false,
        x: 0,
        y: 0,
    }
}

fn popup(id: u64, parent: u64, x: i32, y: i32) -> AppEvent {
    AppEvent::WindowOpened {
        id,
        pid: Some(4),
        title: String::new(),
        width: 2,
        height: 2,
        parent: Some(parent),
        resizable: true,
        popup: true,
        x,
        y,
    }
}

/// The next packet that is not the console's and not a cursor.
fn next(core: &mut AppCore) -> Received {
    loop {
        let packet = core.client.receive().unwrap();
        match core.receive(packet).unwrap() {
            Received::Nothing | Received::Cursor => {}
            other => return other,
        }
    }
}

/// The next frame: its window, and the first byte and size of its surface.
fn next_frame(core: &mut AppCore) -> (u64, u8, u32, u32) {
    let Received::Frame(window, frame) = next(core) else {
        panic!("expected a frame")
    };
    let surface = core.windows[&window].surface().unwrap();
    let seen = (window, surface.pixels[0], surface.width, surface.height);
    assert!(
        surface.pixels.iter().all(|p| *p == seen.1),
        "complete pixels"
    );
    core.release(&frame).unwrap();
    seen
}

fn abs(x: u32, y: u32) -> Message {
    Message::PointerAbs {
        x,
        y,
        width: 100,
        height: 80,
    }
}

#[test]
fn two_windows_get_their_own_frames_one_resizes_and_one_closes() {
    let mut fixture = Fixture::new();
    let mut core = fixture.core();
    assert_eq!(
        core.event(opened(1, "Notepad", 4, 2)).unwrap(),
        vec![Change::Opened(1)]
    );
    assert_eq!(
        core.event(opened(2, "Paint", 2, 2)).unwrap(),
        vec![Change::Opened(2)]
    );
    assert!(
        core.event(opened(2, "Paint", 2, 2)).unwrap().is_empty(),
        "an id opens once"
    );
    fixture.server.publish_window(1, frame(10, 4, 2)).unwrap();
    fixture.server.publish_window(2, frame(20, 2, 2)).unwrap();
    let mut first: BTreeMap<u64, (u8, u32, u32)> = BTreeMap::new();
    for _ in 0..2 {
        let (window, fill, width, height) = next_frame(&mut core);
        first.insert(window, (fill, width, height));
    }
    assert_eq!(first, BTreeMap::from([(1, (10, 4, 2)), (2, (20, 2, 2))]));

    // A size change: a new surface for window 1, and its new size.
    fixture.server.publish_window(1, frame(11, 8, 4)).unwrap();
    assert_eq!(next_frame(&mut core), (1, 11, 8, 4));
    assert_eq!((core.windows[&1].width, core.windows[&1].height), (8, 4));

    // The guest closes window 2: its host window closes, and a frame of it
    // that was on its way is released and dropped.
    assert_eq!(
        core.event(AppEvent::WindowClosed { id: 2 }).unwrap(),
        vec![Change::Closed(2)]
    );
    fixture.server.publish_window(2, frame(21, 2, 2)).unwrap();
    fixture.server.publish_window(1, frame(12, 8, 4)).unwrap();
    assert_eq!(next_frame(&mut core), (1, 12, 8, 4));
    assert!(!core.windows.contains_key(&2));

    // The window cursor (W5) comes to a subscribed viewer as a host cursor.
    fixture
        .server
        .set_window_cursor(Cursor {
            width: 1,
            height: 1,
            hot_x: 0,
            hot_y: 0,
            argb: vec![0, 0, 255, 255],
            x: 0,
            y: 0,
            visible: true,
        })
        .unwrap();
    loop {
        let packet = core.client.receive().unwrap();
        if matches!(core.receive(packet).unwrap(), Received::Cursor)
            && core.cursor.visible
            && core.cursor.has_shape()
        {
            break;
        }
    }
    assert_eq!(
        HostCursor::from_cursor(&core.cursor),
        HostCursor::Shape {
            rgba: vec![255, 0, 0, 255],
            width: 1,
            height: 1,
            hot_x: 0,
            hot_y: 0
        }
    );

    // The slot of window 1 ends: its host window closes.
    fixture.server.window_gone(1);
    assert!(matches!(next(&mut core), Received::Gone(1)));
    assert!(core.windows.is_empty());
    drop(core);
    fixture.stop();
}

#[test]
fn pointer_positions_carry_the_window_and_focus_holds_the_click_until_the_answer() {
    let mut fixture = Fixture::new();
    let mut core = fixture.core();
    core.event(opened(1, "a", 4, 2)).unwrap();
    core.event(opened(2, "b", 2, 2)).unwrap();
    fixture.server.publish_window(1, frame(1, 4, 2)).unwrap();
    fixture.server.publish_window(2, frame(2, 2, 2)).unwrap();
    for _ in 0..2 {
        next_frame(&mut core);
    }
    assert!(fixture.server.place_window(1, 10, 10));
    assert!(fixture.server.place_window(2, 50, 40));

    // Each position names its window: the server lands it on that window.
    core.pointer(1, (3.0, 1.0), (4, 2)).unwrap();
    assert_eq!(fixture.input(&core), vec![abs(13, 11)]);
    core.pointer(2, (1.0, 1.0), (2, 2)).unwrap();
    assert_eq!(fixture.input(&core), vec![abs(51, 41)]);
    assert_eq!(core.entered(2), vec![AppRequest::Raise { id: 2 }]);

    // Window 1 takes the host's focus: its click waits for `focused`.
    let start = Instant::now();
    assert_eq!(
        core.focus(1, true, start).unwrap(),
        vec![AppRequest::Focus { id: 1, seq: 1 }]
    );
    core.pointer(1, (0.0, 0.0), (4, 2)).unwrap();
    core.button(1, 1, true).unwrap();
    assert!(core.holding(1));
    assert_eq!(fixture.input(&core), vec![], "held");
    core.event(AppEvent::Focused {
        id: 1,
        seq: 1,
        ok: true,
    })
    .unwrap();
    assert!(!core.holding(1));
    assert_eq!(
        fixture.input(&core),
        vec![abs(10, 10), Message::Buttons { mask: 1 }],
        "in order, at the answer"
    );
    core.button(1, 1, false).unwrap();
    assert_eq!(fixture.input(&core), vec![Message::Buttons { mask: 0 }]);

    // A key goes to the window with the host's focus only.
    core.key(2, 30, true).unwrap();
    core.key(1, 30, true).unwrap();
    assert_eq!(
        fixture.input(&core),
        vec![Message::Key {
            qcode: "a".into(),
            down: true
        }]
    );

    // Window 2 takes the focus: what window 1 held down is let go, and
    // window 2's click waits. An answer to an older request does not end the
    // hold; the time of HOLD does.
    let later = start + HOLD;
    assert_eq!(
        core.focus(2, true, later).unwrap(),
        vec![AppRequest::Focus { id: 2, seq: 2 }]
    );
    assert_eq!(
        fixture.input(&core),
        vec![Message::Key {
            qcode: "a".into(),
            down: false
        }]
    );
    core.button(2, 4, true).unwrap();
    core.event(AppEvent::Focused {
        id: 2,
        seq: 1,
        ok: true,
    })
    .unwrap();
    core.tick(later + HOLD / 2).unwrap();
    assert!(core.holding(2));
    assert_eq!(core.deadline(), Some(later + HOLD));
    assert_eq!(fixture.input(&core), vec![]);
    core.tick(later + HOLD).unwrap();
    assert!(!core.holding(2));
    assert_eq!(fixture.input(&core), vec![Message::Buttons { mask: 4 }]);

    // The host focus leaves: the button held down is let go.
    assert!(core.focus(2, false, later + HOLD).unwrap().is_empty());
    assert_eq!(fixture.input(&core), vec![Message::Buttons { mask: 0 }]);
    drop(core);
    fixture.stop();
}

#[test]
fn a_client_that_did_not_subscribe_gets_no_window() {
    let mut fixture = Fixture::new();
    let other = fixture.client(AppCore::capabilities());
    // The other client's first console frame, before anything is published.
    let console_frame = |other: &Client| loop {
        match other.receive().unwrap().message {
            Message::SurfaceConfigure { .. }
            | Message::CursorShape { .. }
            | Message::CursorState { .. }
            | Message::LedState { .. } => {}
            Message::FrameReady {
                surface_id,
                buffer,
                seq,
                ..
            } => {
                other.release(surface_id, buffer, seq).unwrap();
                return;
            }
            message => panic!("the other client got {message:?}"),
        }
    };
    console_frame(&other);
    let mut core = fixture.core();
    core.event(opened(1, "a", 2, 2)).unwrap();
    fixture.server.publish_window(1, frame(5, 2, 2)).unwrap();
    assert_eq!(next_frame(&mut core), (1, 5, 2, 2));
    // A new console frame after the window's: the next thing the other
    // client sees is that console frame, nothing of the window before it.
    *fixture.source.0.lock().unwrap() = frame(2, 100, 80);
    fixture.server.publish().unwrap();
    console_frame(&other);
    drop((core, other));
    fixture.stop();
}

fn resize(id: u64, width: u32, height: u32) -> AppRequest {
    AppRequest::Resize { id, width, height }
}

#[test]
fn a_host_resize_is_asked_of_the_guest_and_its_answer_followed() {
    let mut fixture = Fixture::new();
    let mut core = fixture.core();
    core.event(opened(1, "Notepad", 4, 2)).unwrap();
    core.event(AppEvent::WindowOpened {
        id: 2,
        pid: None,
        title: "About".into(),
        width: 2,
        height: 2,
        parent: None,
        resizable: false,
        popup: false,
        x: 0,
        y: 0,
    })
    .unwrap();
    fixture.server.publish_window(1, frame(1, 4, 2)).unwrap();
    assert_eq!(next_frame(&mut core), (1, 1, 4, 2));
    let t0 = Instant::now();

    // The guest window's own size, which the shell set, asks nothing; a
    // window that cannot be resized asks nothing.
    assert!(core.resized(1, (4, 2), t0).is_empty());
    assert!(core.resized(2, (8, 8), t0).is_empty());
    assert_eq!(core.follow(1, t0), Some((4, 2)));

    // A drag: the first size goes at once, the next ones of the burst wait
    // for RESIZE_EVERY and go as one, the last.
    assert_eq!(core.resized(1, (8, 4), t0), vec![resize(1, 8, 4)]);
    let t1 = t0 + RESIZE_EVERY / 5;
    assert!(core.resized(1, (9, 4), t1).is_empty());
    assert!(core.resized(1, (10, 5), t1).is_empty());
    assert_eq!(core.deadline(), Some(t0 + RESIZE_EVERY));
    assert!(core.resize_requests(t0 + RESIZE_EVERY / 2).is_empty());
    let t2 = t0 + RESIZE_EVERY;
    assert_eq!(core.resize_requests(t2), vec![resize(1, 10, 5)]);
    assert!(core.resize_requests(t2).is_empty());

    // A frame of another size while the host waits: the host window keeps
    // the size it asked.
    fixture.server.publish_window(1, frame(2, 8, 4)).unwrap();
    assert_eq!(next_frame(&mut core), (1, 2, 8, 4));
    assert_eq!(core.follow(1, t2), None);
    assert_eq!(core.deadline(), Some(t1 + SETTLE));
    assert!(
        core.settled(t1 + SETTLE - Duration::from_millis(1))
            .is_empty()
    );
    // The guest kept 8x4 (its work area, U7): after SETTLE the host window
    // goes back to it, and the size it then has asks nothing.
    assert_eq!(core.settled(t1 + SETTLE), vec![(1, (8, 4))]);
    assert_eq!(core.deadline(), None);
    assert!(core.resized(1, (8, 4), t1 + SETTLE).is_empty());

    // A frame of the asked size ends the wait at once.
    let t3 = t1 + SETTLE + RESIZE_EVERY;
    assert_eq!(core.resized(1, (6, 3), t3), vec![resize(1, 6, 3)]);
    fixture.server.publish_window(1, frame(3, 6, 3)).unwrap();
    assert_eq!(next_frame(&mut core), (1, 3, 6, 3));
    assert_eq!(core.follow(1, t3), Some((6, 3)));
    assert_eq!(core.deadline(), None);
    drop(core);
    fixture.stop();
}

#[test]
fn popups_are_placed_against_their_root_and_drawn_into_it() {
    let mut fixture = Fixture::new();
    let mut core = fixture.core();
    let mut root = opened(1, "main", 4, 2);
    if let AppEvent::WindowOpened { x, y, .. } = &mut root {
        (*x, *y) = (100, 50);
    }
    core.event(root).unwrap();
    // A menu at (102, 51), and its submenu at (99, 50), past the root's
    // left edge.
    assert_eq!(
        core.event(popup(2, 1, 102, 51)).unwrap(),
        vec![Change::Opened(2)]
    );
    let mut sub = popup(3, 2, 99, 50);
    if let AppEvent::WindowOpened { width, height, .. } = &mut sub {
        (*width, *height) = (2, 1);
    }
    core.event(sub).unwrap();
    // A popup whose parent this viewer does not know is a window of its own.
    core.event(popup(4, 99, 0, 0)).unwrap();

    assert_eq!(core.root(1), None);
    assert_eq!(core.root(2), Some(1));
    assert_eq!(core.root(3), Some(1));
    assert_eq!(core.root(4), None);
    assert_eq!(core.offset(2), Some((2, 1)));
    assert_eq!(core.offset(3), Some((-1, 0)));
    assert_eq!(core.popups_of(1), vec![2, 3]);
    assert!(!core.windows[&2].resizable, "a popup is never resized");
    // A popup is neither raised nor focused: its root keeps the guest focus.
    assert!(core.entered(2).is_empty());
    assert!(core.focus(2, true, Instant::now()).unwrap().is_empty());
    assert!(!core.holding(2));

    // Nothing to draw in before the popups have pixels.
    fixture.server.publish_window(1, frame(10, 4, 2)).unwrap();
    assert_eq!(next_frame(&mut core), (1, 10, 4, 2));
    assert!(core.composed(1).is_none());
    fixture.server.publish_window(2, frame(20, 2, 2)).unwrap();
    fixture.server.publish_window(3, frame(30, 2, 1)).unwrap();
    for _ in 0..2 {
        next_frame(&mut core);
    }
    // Drawn in at their places, the newest on top, clipped to the root.
    let composed = core.composed(1).unwrap();
    assert_eq!((composed.width, composed.height), (4, 2));
    let row = |y: usize| -> Vec<u8> {
        (0..4)
            .map(|x| composed.pixels[y * composed.stride as usize + x * 4])
            .collect()
    };
    assert_eq!(row(0), vec![30, 10, 10, 10]);
    assert_eq!(row(1), vec![10, 10, 20, 20]);
    // The root's own pixels are left alone.
    assert!(
        core.windows[&1]
            .surface()
            .unwrap()
            .pixels
            .iter()
            .all(|p| *p == 10)
    );

    // The root moves in the guest: the popups lie elsewhere against it.
    core.event(AppEvent::WindowChanged {
        id: 1,
        title: None,
        minimized: None,
        focused: None,
        suspended: None,
        x: Some(101),
        y: None,
    })
    .unwrap();
    assert_eq!(core.offset(2), Some((1, 1)));

    // The root closes: its popups have nothing to be shown against.
    core.event(AppEvent::WindowClosed { id: 1 }).unwrap();
    assert_eq!(core.root(2), None);
    assert_eq!(core.offset(3), None);
    drop(core);
    fixture.stop();
}
