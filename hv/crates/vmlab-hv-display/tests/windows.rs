//! Window surfaces (apps console W1 to W3): the `windows` capability, the
//! subscription, one surface per window and `WindowGone`. No test here waits
//! on a clock: an absence is shown by the order of what does arrive.

mod common;
use common::*;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::os::fd::OwnedFd;
use std::os::unix::fs::FileExt;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use vmlab_hv_display::{
    Capabilities as C, Client, DisplayServer, Frame, Message as M, Pixels, Rect, SurfaceKind,
};

fn connect(
    server: &DisplayServer,
    caps: u32,
) -> (Client, std::thread::JoinHandle<std::io::Result<()>>) {
    let (a, b) = UnixStream::pair().unwrap();
    let serving = server.clone();
    let worker = std::thread::spawn(move || serving.serve_native(a));
    (Client::from_stream(b, C(caps)).unwrap(), worker)
}

fn window_frame(fill: u8, width: u32, height: u32, damage: Option<Rect>) -> Frame {
    let mut frame = frame(fill, width, height);
    frame.damage = vec![damage.unwrap_or(Rect {
        x: 0,
        y: 0,
        width,
        height,
    })];
    frame
}

#[derive(Debug, PartialEq, Eq)]
enum Seen {
    Configure {
        window: u64,
        surface: u64,
        width: u32,
        height: u32,
    },
    Frame {
        window: u64,
        surface: u64,
        buffer: u32,
        seq: u64,
        damage: Vec<Rect>,
        fill: u8,
    },
    Gone(u64),
}

/// A client that keeps the descriptors of each window surface and releases
/// the console's own frames as they come.
struct Viewer {
    client: Client,
    surfaces: BTreeMap<u64, (u64, Vec<OwnedFd>)>,
    console: BTreeSet<u64>,
}

impl Viewer {
    fn new(client: Client) -> Self {
        Self {
            client,
            surfaces: BTreeMap::new(),
            console: BTreeSet::new(),
        }
    }

    fn next(&mut self) -> Seen {
        loop {
            let packet = self.client.receive().unwrap();
            match packet.message {
                M::SurfaceConfigure { surface_id, .. } => {
                    self.console.insert(surface_id);
                }
                M::FrameReady {
                    surface_id,
                    buffer,
                    seq,
                    ..
                } if self.console.contains(&surface_id) => {
                    self.client.release(surface_id, buffer, seq).unwrap();
                }
                M::WindowConfigure {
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
                    assert_eq!(
                        (drm_fourcc, stride, modifier, kind, buffers),
                        (
                            vmlab_hv_display::protocol::XRGB8888,
                            width * 4,
                            0,
                            SurfaceKind::Shm,
                            3
                        )
                    );
                    assert_eq!(packet.fds.len(), 3);
                    assert!(
                        !self.console.contains(&surface_id)
                            && !self.surfaces.contains_key(&surface_id),
                        "surface ids are unique in a connection"
                    );
                    self.surfaces.insert(surface_id, (window, packet.fds));
                    return Seen::Configure {
                        window,
                        surface: surface_id,
                        width,
                        height,
                    };
                }
                M::FrameReady {
                    surface_id,
                    buffer,
                    seq,
                    damage,
                    ..
                } => {
                    let (window, fds) = &self.surfaces[&surface_id];
                    let mut first = [0];
                    File::from(fds[buffer as usize].try_clone().unwrap())
                        .read_exact_at(&mut first, 0)
                        .unwrap();
                    return Seen::Frame {
                        window: *window,
                        surface: surface_id,
                        buffer,
                        seq,
                        damage,
                        fill: first[0],
                    };
                }
                M::WindowGone { window } => return Seen::Gone(window),
                M::CursorShape { .. } | M::CursorState { .. } | M::LedState { .. } => {}
                other => panic!("unexpected {other:?}"),
            }
        }
    }

    fn release(&self, seen: &Seen) {
        let Seen::Frame {
            surface,
            buffer,
            seq,
            ..
        } = seen
        else {
            panic!("not a frame: {seen:?}")
        };
        self.client.release(*surface, *buffer, *seq).unwrap();
    }

    fn subscribe(&self, window: u64) {
        self.client.send(&M::WindowSubscribe { window }).unwrap();
    }
}

fn full(width: u32, height: u32) -> Vec<Rect> {
    vec![Rect {
        x: 0,
        y: 0,
        width,
        height,
    }]
}

#[test]
fn one_surface_per_window_damage_resize_and_gone() {
    let (server, ..) = server();
    let (client, worker) = connect(&server, C::FRAMES | C::WINDOWS);
    assert!(client.capabilities.has(C::WINDOWS));
    let mut viewer = Viewer::new(client);
    viewer.subscribe(1);
    viewer.subscribe(2);
    // A subscription to a window that is not live yet waits for it.
    viewer.subscribe(3);
    server
        .publish_window(1, window_frame(10, 4, 2, None))
        .unwrap();
    server
        .publish_window(2, window_frame(20, 2, 2, None))
        .unwrap();
    let mut seen = Vec::new();
    while seen.len() < 4 {
        seen.push(viewer.next());
    }
    let surface = |window| {
        seen.iter()
            .find_map(|s| match s {
                Seen::Configure {
                    window: w, surface, ..
                } if *w == window => Some(*surface),
                _ => None,
            })
            .unwrap()
    };
    let (one, two) = (surface(1), surface(2));
    assert_ne!(one, two);
    for (window, fill, width, height) in [(1, 10, 4, 2), (2, 20, 2, 2)] {
        assert!(seen.contains(&Seen::Configure {
            window,
            surface: surface(window),
            width,
            height
        }));
        let frame = seen
            .iter()
            .find(|s| matches!(s, Seen::Frame { window: w, .. } if *w == window))
            .unwrap();
        assert!(
            matches!(frame, Seen::Frame { fill: f, damage, seq: 1, .. } if *f == fill && *damage == full(width, height)),
            "{frame:?}"
        );
        viewer.release(frame);
    }
    // Damage of the next frame of the same window, on the same surface.
    let damage = Rect {
        x: 1,
        y: 0,
        width: 1,
        height: 1,
    };
    server
        .publish_window(1, window_frame(11, 4, 2, Some(damage)))
        .unwrap();
    let next = viewer.next();
    assert!(
        matches!(&next, Seen::Frame { window: 1, surface: s, seq: 2, damage: d, fill: 11, .. } if *s == one && *d == vec![damage]),
        "{next:?}"
    );
    viewer.release(&next);
    // A size change gets a new surface of the same window.
    server
        .publish_window(1, window_frame(12, 8, 4, None))
        .unwrap();
    let Seen::Configure {
        window: 1,
        surface: resized,
        width: 8,
        height: 4,
    } = viewer.next()
    else {
        panic!("expected a new configure of window 1")
    };
    assert!(resized != one && resized != two);
    let next = viewer.next();
    assert!(matches!(&next, Seen::Frame { surface, fill: 12, seq: 3, .. } if *surface == resized));
    viewer.release(&next);
    // The window that was waited for.
    server
        .publish_window(3, window_frame(30, 1, 1, None))
        .unwrap();
    assert!(matches!(viewer.next(), Seen::Configure { window: 3, .. }));
    let next = viewer.next();
    assert!(matches!(
        &next,
        Seen::Frame {
            window: 3,
            fill: 30,
            ..
        }
    ));
    viewer.release(&next);
    server.window_gone(2);
    assert_eq!(viewer.next(), Seen::Gone(2));
    assert_eq!(server.windows(), vec![1, 3]);
    drop(viewer);
    server.shutdown();
    let _ = worker.join().unwrap();
}

#[test]
fn a_client_gets_only_the_windows_it_subscribed_to() {
    let (server, ..) = server();
    let (client, worker) = connect(&server, C::FRAMES | C::WINDOWS);
    let mut viewer = Viewer::new(client);
    viewer.subscribe(1);
    // Window 2 is published first, each time: if the client could get it, it
    // would come before the frame of window 1 that follows it.
    server
        .publish_window(2, window_frame(20, 1, 1, None))
        .unwrap();
    server
        .publish_window(1, window_frame(10, 1, 1, None))
        .unwrap();
    assert!(matches!(viewer.next(), Seen::Configure { window: 1, .. }));
    let next = viewer.next();
    assert!(matches!(
        &next,
        Seen::Frame {
            window: 1,
            fill: 10,
            ..
        }
    ));
    viewer.release(&next);
    server
        .publish_window(2, window_frame(21, 1, 1, None))
        .unwrap();
    server.window_gone(2);
    server
        .publish_window(1, window_frame(11, 1, 1, None))
        .unwrap();
    let next = viewer.next();
    assert!(
        matches!(
            &next,
            Seen::Frame {
                window: 1,
                fill: 11,
                ..
            }
        ),
        "{next:?}"
    );
    viewer.release(&next);
    // An unsubscribed window is forgotten: its end sends nothing either.
    viewer
        .client
        .send(&M::WindowUnsubscribe { window: 1 })
        .unwrap();
    viewer.subscribe(4);
    // Window 4's configure shows that the server has read both requests.
    server
        .publish_window(4, window_frame(40, 1, 1, None))
        .unwrap();
    assert!(matches!(viewer.next(), Seen::Configure { window: 4, .. }));
    let next = viewer.next();
    assert!(matches!(
        &next,
        Seen::Frame {
            window: 4,
            fill: 40,
            ..
        }
    ));
    viewer.release(&next);
    server
        .publish_window(1, window_frame(12, 1, 1, None))
        .unwrap();
    server.window_gone(1);
    server
        .publish_window(4, window_frame(41, 1, 1, None))
        .unwrap();
    let next = viewer.next();
    assert!(
        matches!(
            &next,
            Seen::Frame {
                window: 4,
                fill: 41,
                ..
            }
        ),
        "{next:?}"
    );
    drop(viewer);
    server.shutdown();
    let _ = worker.join().unwrap();
}

#[test]
fn held_window_frames_wait_for_a_release_and_skips_get_full_damage() {
    let (server, ..) = server();
    let (client, worker) = connect(&server, C::FRAMES | C::WINDOWS);
    let mut viewer = Viewer::new(client);
    viewer.subscribe(7);
    let damage = Some(Rect {
        x: 0,
        y: 0,
        width: 1,
        height: 1,
    });
    let mut held = Vec::new();
    server
        .publish_window(7, window_frame(1, 2, 2, None))
        .unwrap();
    assert!(matches!(viewer.next(), Seen::Configure { window: 7, .. }));
    held.push(viewer.next());
    for fill in [2, 3] {
        server
            .publish_window(7, window_frame(fill, 2, 2, damage))
            .unwrap();
        held.push(viewer.next());
    }
    let buffers: BTreeSet<_> = held
        .iter()
        .map(|s| match s {
            Seen::Frame { buffer, .. } => *buffer,
            _ => panic!("{s:?}"),
        })
        .collect();
    assert_eq!(buffers.len(), 3, "three buffers, none reused while held");
    // All three are held: frames 4 and 5 wait, and only the newest is sent.
    server
        .publish_window(7, window_frame(4, 2, 2, damage))
        .unwrap();
    server
        .publish_window(7, window_frame(5, 2, 2, damage))
        .unwrap();
    viewer.release(&held[0]);
    let next = viewer.next();
    assert!(
        matches!(&next, Seen::Frame { seq: 5, fill: 5, damage: d, .. } if *d == full(2, 2)),
        "{next:?}"
    );
    // A release that names no held frame closes the connection.
    viewer.release(&held[0]);
    assert!(viewer.client.receive().is_err());
    let _ = worker.join().unwrap();
    server.shutdown();
}

#[test]
fn without_the_capability_a_client_sees_no_window_and_may_not_subscribe() {
    let (server, ..) = server();
    server
        .publish_window(1, window_frame(10, 1, 1, None))
        .unwrap();
    let (client, worker) = connect(&server, C::FRAMES);
    assert!(!client.capabilities.has(C::WINDOWS));
    assert!(matches!(
        client.receive().unwrap().message,
        M::SurfaceConfigure { .. }
    ));
    assert!(matches!(
        client.receive().unwrap().message,
        M::FrameReady { .. }
    ));
    client.send(&M::WindowSubscribe { window: 1 }).unwrap();
    assert!(client.receive().is_err());
    assert!(worker.join().unwrap().is_err());
    server.shutdown();
}

#[test]
fn window_publications_are_checked() {
    let (server, ..) = server();
    assert!(
        server
            .publish_window(0, window_frame(1, 1, 1, None))
            .is_err()
    );
    let mut dma = window_frame(1, 1, 1, None);
    dma.pixels = Pixels::Dmabuf {
        fd: Arc::new(OwnedFd::from(tempfile::tempfile().unwrap())),
        acquire: None,
    };
    assert!(server.publish_window(1, dma).is_err());
    for window in 1..=vmlab_hv_display::MAX_WINDOWS as u64 {
        server
            .publish_window(window, window_frame(1, 1, 1, None))
            .unwrap();
    }
    assert!(
        server
            .publish_window(1000, window_frame(1, 1, 1, None))
            .is_err()
    );
    server.window_gone(1);
    server
        .publish_window(1000, window_frame(1, 1, 1, None))
        .unwrap();
    // A connection may hold a bounded number of subscriptions.
    let (client, worker) = connect(&server, C::WINDOWS);
    for window in 0..=vmlab_hv_display::MAX_SUBSCRIPTIONS as u64 {
        client
            .send(&M::WindowSubscribe {
                window: 5000 + window,
            })
            .unwrap();
    }
    assert!(client.receive().is_err());
    assert!(worker.join().unwrap().is_err());
    server.shutdown();
}

/// W4: a pointer inside a window lands on the desktop at the window's
/// position plus the pointer, clamped to the window and to the console.
#[test]
fn a_window_pointer_lands_at_the_window_position_on_the_desktop() {
    let (server, source, messages) = channel_server();
    *source.0.lock().unwrap() = frame(1, 100, 80);
    server.publish().unwrap();
    server
        .publish_window(5, window_frame(1, 10, 10, None))
        .unwrap();
    assert!(server.place_window(5, 20, 30));
    assert!(!server.place_window(6, 1, 1), "window 6 is not live");
    let (client, worker) = connect(&server, C::INPUT | C::WINDOWS);
    let pointer = |window, x, y| client.send(&M::WindowPointer { window, x, y }).unwrap();
    let abs = |x, y| M::PointerAbs {
        x,
        y,
        width: 100,
        height: 80,
    };
    // The server reads the window's position when the message arrives, and
    // the input queue merges pointer moves in a row: each move is followed
    // by a mark and seen before the next.
    let mark = M::Buttons { mask: 1 };
    let moved = |window, x, y| {
        pointer(window, x, y);
        client.send(&mark).unwrap();
        up_to(&messages, &mark)
    };
    assert_eq!(moved(5, 3, 4), vec![abs(23, 34)]);
    // Past the window's own edge: clamped to its last pixel.
    assert_eq!(moved(5, 50, 50), vec![abs(29, 39)]);
    // A window that is not live: the move goes nowhere.
    assert_eq!(moved(9, 1, 1), vec![]);
    // A window partly off the desktop: clamped to the console's frame.
    assert!(server.place_window(5, -5, 75));
    assert_eq!(moved(5, 0, 9), vec![abs(0, 79)]);
    drop(client);
    let _ = worker.join().unwrap();

    // Without the input capability a WindowPointer closes the connection.
    let (client, worker) = connect(&server, C::WINDOWS);
    client
        .send(&M::WindowPointer {
            window: 5,
            x: 0,
            y: 0,
        })
        .unwrap();
    assert!(client.receive().is_err());
    assert!(worker.join().unwrap().is_err());
    server.shutdown();
}

/// U10: on a guest with more than one monitor the absolute pointer spans
/// the guest's virtual desktop. Once the helper reports that desktop, a
/// window pointer is given relative to its top left corner and scaled to its
/// size, so a window on a second monitor, left of or right of the console's
/// frame, is reached; without a report the console's frame stays the bound.
#[test]
fn a_window_pointer_spans_the_guest_desktop_of_several_monitors() {
    let (server, source, messages) = channel_server();
    *source.0.lock().unwrap() = frame(1, 100, 80);
    server.publish().unwrap();
    server
        .publish_window(5, window_frame(1, 10, 10, None))
        .unwrap();
    // A window on a second monitor, right of the primary one.
    assert!(server.place_window(5, 150, 20));
    let (client, worker) = connect(&server, C::INPUT | C::WINDOWS);
    let mark = M::Buttons { mask: 1 };
    let moved = |x, y| {
        client.send(&M::WindowPointer { window: 5, x, y }).unwrap();
        client.send(&mark).unwrap();
        up_to(&messages, &mark)
    };
    let abs = |x, y, width, height| M::PointerAbs {
        x,
        y,
        width,
        height,
    };
    // No desktop yet: the console's frame clamps it to its right edge.
    assert_eq!(moved(3, 4), vec![abs(99, 24, 100, 80)]);
    // Two monitors side by side: 100x80 at the origin, 120x90 right of it.
    server.set_window_desktop(Some(vmlab_hv_display::Desktop {
        x: 0,
        y: 0,
        width: 220,
        height: 90,
    }));
    assert_eq!(moved(3, 4), vec![abs(153, 24, 220, 90)]);
    // The second monitor left of the primary one: the desktop starts at a
    // negative x, and a window there has a negative position.
    server.set_window_desktop(Some(vmlab_hv_display::Desktop {
        x: -120,
        y: -10,
        width: 220,
        height: 90,
    }));
    assert!(server.place_window(5, -110, -5));
    assert_eq!(moved(3, 4), vec![abs(13, 9, 220, 90)]);
    // Past the desktop's edge: clamped to it.
    assert!(server.place_window(5, -125, 75));
    assert_eq!(moved(0, 9), vec![abs(0, 89, 220, 90)]);
    // The report gone (a reset): the console's frame again.
    server.set_window_desktop(None);
    assert!(server.place_window(5, 20, 30));
    assert_eq!(moved(3, 4), vec![abs(23, 34, 100, 80)]);
    drop(client);
    let _ = worker.join().unwrap();
    server.shutdown();
}

fn cursor(width: u32, visible: bool) -> vmlab_hv_display::Cursor {
    vmlab_hv_display::Cursor {
        width,
        height: 1,
        hot_x: 0,
        hot_y: 0,
        argb: vec![0xff; width as usize * 4],
        x: 7,
        y: 8,
        visible,
    }
}

/// The next cursor a client gets, as (width, x, y, visible).
fn next_cursor(client: &Client) -> (u32, i32, i32, bool) {
    let width = loop {
        match client.receive().unwrap().message {
            M::CursorShape { width, .. } => break width,
            M::LedState { .. } => {}
            other => panic!("unexpected {other:?}"),
        }
    };
    match client.receive().unwrap().message {
        M::CursorState { x, y, visible } => (width, x, y, visible),
        other => panic!("unexpected {other:?}"),
    }
}

/// W5: a connection that holds a window subscription gets the window
/// device's cursor, without a position, in place of the console's.
#[test]
fn a_subscribed_connection_gets_the_window_cursor_in_place_of_the_console_cursor() {
    let (server, ..) = server();
    server.set_cursor(cursor(2, true)).unwrap();
    server.set_window_cursor(cursor(3, true)).unwrap();
    let (client, worker) = connect(&server, C::CURSOR | C::WINDOWS);
    assert_eq!(next_cursor(&client), (2, 7, 8, true), "the console's");
    client.send(&M::WindowSubscribe { window: 4 }).unwrap();
    assert_eq!(next_cursor(&client), (3, 0, 0, true), "the window device's");
    server.set_window_cursor(cursor(5, false)).unwrap();
    assert_eq!(next_cursor(&client), (5, 0, 0, false));
    // A change of the console's cursor is not sent to this connection: the
    // next cursor it gets is the window device's.
    server.set_cursor(cursor(6, true)).unwrap();
    server.set_window_cursor(cursor(1, true)).unwrap();
    assert_eq!(next_cursor(&client), (1, 0, 0, true));
    client.send(&M::WindowUnsubscribe { window: 4 }).unwrap();
    assert_eq!(next_cursor(&client), (6, 7, 8, true), "the console's again");
    // An invalid shape is refused and changes nothing.
    let mut bad = cursor(2, true);
    bad.hot_x = 5;
    assert!(server.set_window_cursor(bad).is_err());
    drop(client);
    let _ = worker.join().unwrap();
    server.shutdown();
}
