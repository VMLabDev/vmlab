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
    AppCore, AppEvent, AppRequest, Change, DropPlan, HOLD, HostCursor, RESIZE_EVERY, Received,
    SETTLE,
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
        dpi: None,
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
        dpi: None,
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
        vec![
            AppRequest::Raise { id: 1 },
            AppRequest::Focus { id: 1, seq: 1 }
        ]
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

    // A key goes to the window with the host's focus.
    assert!(core.key(1, 30, true, start).unwrap().is_empty());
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
        vec![
            AppRequest::Raise { id: 2 },
            AppRequest::Focus { id: 2, seq: 2 }
        ]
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

/// F6: a Wayland seat with a keyboard and no pointer. No pointer enters the
/// host window, so `entered` and `pointer` are never called: the focus alone
/// raises and focuses the guest window, and the keys reach the display
/// server. A key on a window the core does not hold as focused (a focus
/// event missed, or a display reconnect in between) takes the focus itself,
/// and a reconnect keeps the focus.
#[test]
fn keys_reach_the_guest_on_a_seat_with_a_keyboard_and_no_pointer() {
    let key = |qcode: &str, down| Message::Key {
        qcode: qcode.into(),
        down,
    };
    let mut fixture = Fixture::new();
    let mut core = fixture.core();
    core.event(opened(1, "a", 4, 2)).unwrap();
    core.event(opened(2, "b", 2, 2)).unwrap();
    fixture.server.publish_window(1, frame(1, 4, 2)).unwrap();
    fixture.server.publish_window(2, frame(2, 2, 2)).unwrap();
    for _ in 0..2 {
        next_frame(&mut core);
    }

    // The keyboard enters window 1: the guest window is raised, as a pointer
    // entering it would, and focused. Keys typed before the answer wait.
    let start = Instant::now();
    assert_eq!(
        core.focus(1, true, start).unwrap(),
        vec![
            AppRequest::Raise { id: 1 },
            AppRequest::Focus { id: 1, seq: 1 }
        ]
    );
    assert!(core.key(1, 35, true, start).unwrap().is_empty());
    assert!(core.key(1, 35, false, start).unwrap().is_empty());
    assert_eq!(fixture.input(&core), vec![], "held for the answer");
    core.event(AppEvent::Focused {
        id: 1,
        seq: 1,
        ok: true,
    })
    .unwrap();
    assert_eq!(fixture.input(&core), vec![key("h", true), key("h", false)]);
    assert!(core.key(1, 18, true, start).unwrap().is_empty());
    assert!(core.key(1, 18, false, start).unwrap().is_empty());
    assert_eq!(fixture.input(&core), vec![key("e", true), key("e", false)]);

    // The display reconnects: the host focus has not moved, keys still go.
    let client = Arc::new(fixture.client(AppCore::capabilities()));
    core.reconnect(client).unwrap();
    assert!(core.key(1, 38, true, start).unwrap().is_empty());
    assert_eq!(fixture.input(&core), vec![key("l", true)]);
    assert!(core.key(1, 38, false, start).unwrap().is_empty());
    assert_eq!(fixture.input(&core), vec![key("l", false)]);

    // A key arrives on window 2 with no focus event before it: the host
    // gives keys to its focused window only, so window 2 takes the focus,
    // and the key waits for the answer like a key after a focus event.
    let later = start + HOLD;
    assert_eq!(
        core.key(2, 24, true, later).unwrap(),
        vec![
            AppRequest::Raise { id: 2 },
            AppRequest::Focus { id: 2, seq: 2 }
        ]
    );
    assert!(core.holding(2));
    assert_eq!(fixture.input(&core), vec![]);
    core.event(AppEvent::Focused {
        id: 2,
        seq: 2,
        ok: true,
    })
    .unwrap();
    assert_eq!(fixture.input(&core), vec![key("o", true)]);
    assert!(core.key(2, 24, false, later).unwrap().is_empty());
    assert_eq!(fixture.input(&core), vec![key("o", false)]);

    // A release alone takes no focus: it has no press to end.
    assert!(core.key(1, 24, false, later).unwrap().is_empty());
    assert_eq!(fixture.input(&core), vec![]);
    drop(core);
    fixture.stop();
}

/// F6 on a fresh Windows profile: the Start menu that opens at the first
/// logon holds the guest's foreground, and the guest refuses the focus. On a
/// seat with no pointer no click can take it later, so each press after a
/// refusal asks again and waits for the answer: the first goes to the Start
/// menu once more (Escape closes it), the next one finds the guest window
/// free to take the focus. Once the guest grants it, keys go straight on.
#[test]
fn a_key_after_a_refused_focus_asks_for_the_focus_again() {
    let key = |qcode: &str, down| Message::Key {
        qcode: qcode.into(),
        down,
    };
    let mut fixture = Fixture::new();
    let mut core = fixture.core();
    core.event(opened(1, "a", 4, 2)).unwrap();
    fixture.server.publish_window(1, frame(1, 4, 2)).unwrap();
    next_frame(&mut core);

    let start = Instant::now();
    assert_eq!(
        core.focus(1, true, start).unwrap(),
        vec![
            AppRequest::Raise { id: 1 },
            AppRequest::Focus { id: 1, seq: 1 }
        ]
    );
    core.event(AppEvent::Focused {
        id: 1,
        seq: 1,
        ok: false,
    })
    .unwrap();
    assert!(!core.holding(1));

    // Escape: the focus is asked for again, and refused again; the key goes
    // to what the guest has in front, the Start menu.
    assert_eq!(
        core.key(1, 1, true, start).unwrap(),
        vec![
            AppRequest::Raise { id: 1 },
            AppRequest::Focus { id: 1, seq: 2 }
        ]
    );
    assert!(core.holding(1));
    assert_eq!(fixture.input(&core), vec![], "held for the answer");
    core.event(AppEvent::Focused {
        id: 1,
        seq: 2,
        ok: false,
    })
    .unwrap();
    assert!(
        core.key(1, 1, false, start).unwrap().is_empty(),
        "a release asks nothing"
    );
    assert_eq!(
        fixture.input(&core),
        vec![key("esc", true), key("esc", false)]
    );

    // The next press asks again, and the guest grants the focus now.
    assert_eq!(
        core.key(1, 35, true, start).unwrap(),
        vec![
            AppRequest::Raise { id: 1 },
            AppRequest::Focus { id: 1, seq: 3 }
        ]
    );
    core.event(AppEvent::Focused {
        id: 1,
        seq: 3,
        ok: true,
    })
    .unwrap();
    assert!(core.key(1, 35, false, start).unwrap().is_empty());
    assert_eq!(fixture.input(&core), vec![key("h", true), key("h", false)]);

    // Granted: keys go on with no request.
    assert!(core.key(1, 18, true, start).unwrap().is_empty());
    assert!(core.key(1, 18, false, start).unwrap().is_empty());
    assert_eq!(fixture.input(&core), vec![key("e", true), key("e", false)]);

    // An answer to an older request does not mark a newer one refused.
    let later = start + HOLD;
    assert_eq!(core.focus(1, true, later).unwrap().len(), 2);
    core.event(AppEvent::Focused {
        id: 1,
        seq: 3,
        ok: false,
    })
    .unwrap();
    core.tick(later + HOLD).unwrap();
    assert!(core.key(1, 18, true, later + HOLD).unwrap().is_empty());
    assert_eq!(fixture.input(&core), vec![key("e", true)]);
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
        dpi: None,
    })
    .unwrap();
    fixture.server.publish_window(1, frame(1, 4, 2)).unwrap();
    assert_eq!(next_frame(&mut core), (1, 1, 4, 2));
    let t0 = Instant::now();

    // The guest window's own size, which the shell set, asks nothing; a
    // window that cannot be resized asks nothing.
    assert!(core.resized(1, (4, 2), 1., t0).is_empty());
    assert!(core.resized(2, (8, 8), 1., t0).is_empty());
    assert!(core.follow(1, t0));

    // A drag: the first size goes at once, the next ones of the burst wait
    // for RESIZE_EVERY and go as one, the last.
    assert_eq!(core.resized(1, (8, 4), 1., t0), vec![resize(1, 8, 4)]);
    let t1 = t0 + RESIZE_EVERY / 5;
    assert!(core.resized(1, (9, 4), 1., t1).is_empty());
    assert!(core.resized(1, (10, 5), 1., t1).is_empty());
    assert_eq!(core.deadline(), Some(t0 + RESIZE_EVERY));
    assert!(core.resize_requests(t0 + RESIZE_EVERY / 2).is_empty());
    let t2 = t0 + RESIZE_EVERY;
    assert_eq!(core.resize_requests(t2), vec![resize(1, 10, 5)]);
    assert!(core.resize_requests(t2).is_empty());

    // A frame of another size while the host waits: the host window keeps
    // the size it asked.
    fixture.server.publish_window(1, frame(2, 8, 4)).unwrap();
    assert_eq!(next_frame(&mut core), (1, 2, 8, 4));
    assert!(!core.follow(1, t2));
    assert_eq!(core.deadline(), Some(t1 + SETTLE));
    assert!(
        core.settled(t1 + SETTLE - Duration::from_millis(1))
            .is_empty()
    );
    // The guest kept 8x4 (its work area, U7): after SETTLE the host window
    // goes back to it, and the size it then has asks nothing.
    assert_eq!(core.settled(t1 + SETTLE), vec![1]);
    assert_eq!(core.deadline(), None);
    assert!(core.resized(1, (8, 4), 1., t1 + SETTLE).is_empty());

    // A frame of the asked size ends the wait at once.
    let t3 = t1 + SETTLE + RESIZE_EVERY;
    assert_eq!(core.resized(1, (6, 3), 1., t3), vec![resize(1, 6, 3)]);
    fixture.server.publish_window(1, frame(3, 6, 3)).unwrap();
    assert_eq!(next_frame(&mut core), (1, 3, 6, 3));
    assert!(core.follow(1, t3));
    assert_eq!(core.deadline(), None);

    // AC10: a host window shows the guest window at the host's scale, and a
    // host resize asks for guest pixels. A guest window at 192 DPI on a
    // host at scale 1 has a host window of half its pixels.
    let mut hidpi = opened(3, "HiDPI", 8, 4);
    if let AppEvent::WindowOpened { dpi, .. } = &mut hidpi {
        *dpi = Some(192);
    }
    core.event(hidpi).unwrap();
    assert!(core.resized(3, (4, 2), 1., t3).is_empty(), "its own size");
    assert_eq!(core.resized(3, (5, 3), 1., t3), vec![resize(3, 10, 6)]);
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
        dpi: None,
    })
    .unwrap();
    assert_eq!(core.offset(2), Some((1, 1)));

    // The root closes: its popups have nothing to be shown against.
    core.event(AppEvent::WindowClosed { id: 1 }).unwrap();
    assert_eq!(core.root(2), None);
    assert_eq!(core.offset(3), None);
    drop(core);
}

/// AC10: the guest window's DPI sizes its host window at the host's scale,
/// from the record that opens it and from a change when it moves to a
/// monitor of another scale; a window from an agent before AC10 is 96.
#[test]
fn the_host_size_follows_the_guest_dpi_and_the_host_scale() {
    let mut fixture = Fixture::new();
    let mut core = fixture.core();
    core.event(AppEvent::WindowOpened {
        id: 1,
        pid: None,
        title: "Notepad".into(),
        width: 300,
        height: 150,
        parent: None,
        resizable: true,
        popup: false,
        x: 0,
        y: 0,
        dpi: Some(144),
    })
    .unwrap();
    core.event(opened(2, "old agent", 300, 150)).unwrap();
    // Before a frame: the size the record gave.
    assert_eq!(core.host_size(1, 1.), Some((200, 100)));
    assert_eq!(core.host_size(1, 1.5), Some((300, 150)), "pixel for pixel");
    assert_eq!(core.host_size(2, 2.), Some((600, 300)));
    // After a frame: the surface's size.
    fixture
        .server
        .publish_window(1, frame(10, 600, 300))
        .unwrap();
    assert_eq!(next_frame(&mut core), (1, 10, 600, 300));
    assert_eq!(core.host_size(1, 1.), Some((400, 200)));
    // The window moved to a monitor at 100 %.
    assert_eq!(
        core.event(AppEvent::WindowChanged {
            id: 1,
            title: None,
            minimized: None,
            focused: None,
            suspended: None,
            x: None,
            y: None,
            dpi: Some(96),
        })
        .unwrap(),
        vec![Change::Changed(1)]
    );
    assert_eq!(core.host_size(1, 1.), Some((600, 300)));
    assert_eq!(core.host_size(9, 1.), None, "no such window");
    fixture.stop();
}

/// AC10: files dropped on a host window go into the session's drop folder
/// under names Windows takes, a second file of a name gets a number, the
/// drop lands on the guest window's pixel under the host point, and a folder
/// or a drop before the agent named its folder is refused by name.
#[test]
fn a_drop_is_planned_into_the_drop_folder_and_lands_under_the_point() {
    let mut fixture = Fixture::new();
    let mut core = fixture.core();
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("notes:1.txt");
    let b = dir.path().join("b.txt");
    std::fs::write(&a, b"a").unwrap();
    std::fs::write(&b, b"b").unwrap();
    core.event(opened(1, "Notepad", 40, 20)).unwrap();
    fixture.server.publish_window(1, frame(10, 40, 20)).unwrap();
    assert_eq!(next_frame(&mut core), (1, 10, 40, 20));

    let refused = core
        .plan_drop(1, std::slice::from_ref(&a), (10., 10.), (80, 40))
        .unwrap_err();
    assert!(refused.contains("named no folder"), "{refused}");
    assert!(
        core.event(AppEvent::DropFolder {
            path: r"C:\Users\dev\Downloads\vmlab-drops\1-9\".into(),
        })
        .unwrap()
        .is_empty()
    );
    // A host window at twice the guest's pixels: the centre is pixel 20, 10.
    let plan = core
        .plan_drop(1, &[a.clone(), b.clone()], (40., 20.), (80, 40))
        .unwrap();
    assert_eq!(
        plan,
        DropPlan {
            window: 1,
            x: 20,
            y: 10,
            copies: vec![
                (
                    a.clone(),
                    r"C:\Users\dev\Downloads\vmlab-drops\1-9\notes_1.txt".into()
                ),
                (
                    b.clone(),
                    r"C:\Users\dev\Downloads\vmlab-drops\1-9\b.txt".into()
                ),
            ],
        }
    );
    assert_eq!(
        plan.request(),
        AppRequest::Drop {
            id: 1,
            x: 20,
            y: 10,
            paths: vec![
                r"C:\Users\dev\Downloads\vmlab-drops\1-9\notes_1.txt".into(),
                r"C:\Users\dev\Downloads\vmlab-drops\1-9\b.txt".into(),
            ],
        }
    );
    // The same name again, in another case: a number, not the first's place.
    let again = dir.path().join("B.TXT");
    std::fs::write(&again, b"B").unwrap();
    let plan = core.plan_drop(1, &[again], (0., 0.), (80, 40)).unwrap();
    assert_eq!(
        plan.copies[0].1,
        r"C:\Users\dev\Downloads\vmlab-drops\1-9\B (2).TXT"
    );
    assert_eq!((plan.x, plan.y), (0, 0));
    let refused = core
        .plan_drop(1, &[dir.path().to_path_buf()], (0., 0.), (80, 40))
        .unwrap_err();
    assert!(refused.contains("only files"), "{refused}");
    assert!(core.plan_drop(2, &[b], (0., 0.), (80, 40)).is_err());
    fixture.stop();
}

#[test]
fn failed_drops_are_logged_with_the_window_title_and_reason() {
    let mut fixture = Fixture::new();
    let mut core = fixture.core();
    core.event(opened(1, "Notepad", 40, 20)).unwrap();
    for reason in [
        "the capture helper ended",
        "the window under the drop point took no files",
    ] {
        assert_eq!(
            core.event(AppEvent::Dropped {
                id: 1,
                ok: false,
                detail: reason.into(),
            })
            .unwrap(),
            vec![Change::Log(format!(
                "the drop on \"Notepad\" failed: {reason}"
            ))]
        );
    }
    fixture.stop();
}
