//! What a way to draw costs on a desktop: pictures per second in the window, the time
//! from a click to the picture that it changed, and the processor time. Not part of the
//! test run. It needs the X server of `DISPLAY`, and a desktop of 1920x1080 or more:
//!
//! ```text
//! VMLAB_VIEWER_DRAW=x11 cargo test --release -p vmlab-hv-viewer --test speed -- --ignored --nocapture
//! ```
//!
//! `VMLAB_VIEWER_TEST_BINARY` names another viewer. The results for WSL are in
//! `docs/plans/server-mode/s4-wsl.md`.
//!
//! The machine paints and has no guest. Each picture has its number and the number of
//! clicks as colours in its first pixels, and a second X11 connection reads them from
//! the window. So a picture counts when the X server has it.
//!
//! A desktop can show fewer, as that of Windows does for WSL. When it is the desktop of a
//! VM, `on_the_screen` reads the same pixels from the screen of the VM, from outside. It
//! needs the `display.sock` of the VM in `VMLAB_VIEWER_SPEED_SCREEN`, and makes the clicks.
//! Set `VMLAB_VIEWER_SPEED_CLICKS=off` in the VM then, and start both at the same time.

use std::os::unix::fs::FileExt as _;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use vmlab_hv_display::protocol::XRGB8888;
use vmlab_hv_display::{
    Capabilities, Client, DisplayServer, Frame, FrameFlags, FrameSource, InputSink, Message,
    Pixels, Rect,
};
use vmlab_hv_tests::process::ManagedChild;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, ConfigureWindowAux, ConnectionExt as _, ImageFormat,
    MOTION_NOTIFY_EVENT,
};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

const SIZE: (u32, u32) = (1920, 1080);
const TICK: Duration = Duration::from_nanos(1_000_000_000 / 60);
const RUN: Duration = Duration::from_secs(8);
/// Between two clicks. It does not fall together with the pictures.
const CLICKS: Duration = Duration::from_millis(397);

/// After the values of a picture, so that it can be found on a screen.
const MARK: [u32; 3] = [0x12_34_56, 0xfe_dc_ba, 0x0f_ed_87];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scene {
    /// One more character in each picture.
    Text,
    /// 60 % of the width moves up by three lines.
    Scroll,
    /// 44 % of the screen has another picture.
    Video,
}

fn random(state: &mut u32) -> u32 {
    *state ^= *state << 13;
    *state ^= *state >> 17;
    *state ^= *state << 5;
    *state
}

fn glyph(to: &mut [u8], (x, y): (u32, u32), number: u32) {
    let mut state = number.wrapping_mul(2_654_435_761) | 1;
    for dy in 2..14 {
        for dx in 1..7 {
            let ink = [230, 230, 120, 30, 30][random(&mut state) as usize % 5];
            let at = (((y + dy) * SIZE.0 + x + dx) * 4) as usize;
            to[at..at + 3].fill(ink);
        }
    }
}

fn paint(scene: Scene, step: u32) -> Vec<u8> {
    let mut picture = [30, 30, 30, 0].repeat((SIZE.0 * SIZE.1) as usize);
    let page = SIZE.0 * 6 / 10;
    let first = if scene == Scene::Scroll { step * 3 } else { 0 };
    for line in 1..SIZE.1 / 16 {
        let mut state = (first + line).wrapping_mul(40_503) | 1;
        for column in 0..20 + random(&mut state) % (page / 8 - 24) {
            let number = random(&mut state) % 90;
            if number > 12 {
                glyph(&mut picture, (column * 8, line * 16), number);
            }
        }
    }
    match scene {
        Scene::Text => {
            for column in 0..step {
                glyph(&mut picture, (page + 16 + column * 8, 32), column + 13);
            }
        }
        Scene::Scroll => {}
        Scene::Video => {
            let mut state = step + 1;
            for y in SIZE.1 / 6..SIZE.1 * 5 / 6 {
                for x in SIZE.0 / 6..SIZE.0 * 5 / 6 {
                    let at = ((y * SIZE.0 + x) * 4) as usize;
                    let noise = (random(&mut state) % 6) as u8;
                    for (byte, speed) in [5, 8, 2].into_iter().enumerate() {
                        let soft = ((x + step * speed) / 9 + (y + step * 3) / 7) % 200;
                        picture[at + byte] = soft as u8 + noise;
                    }
                }
            }
        }
    }
    picture
}

struct Source(Mutex<Frame>);

impl FrameSource for Source {
    fn frame(&self) -> std::io::Result<Frame> {
        Ok(self.0.lock().unwrap().clone())
    }

    fn readback(&self, _: &Frame) -> std::io::Result<Vec<u8>> {
        unreachable!("the pictures are in memory")
    }
}

#[derive(Default)]
struct Clicks(AtomicU32);

impl InputSink for Clicks {
    fn input(&self, message: Message) {
        if message == (Message::Buttons { mask: 1 }) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
}

/// Paints until the end, and gives the pictures per second.
fn machine(display: &DisplayServer, scene: Scene, clicks: &Clicks, end: Instant) -> f64 {
    let mut pictures: Vec<_> = (0..12).map(|step| Arc::new(paint(scene, step))).collect();
    let rect = |x, y, width, height| Rect {
        x,
        y,
        width,
        height,
    };
    let page = SIZE.0 * 6 / 10;
    let area = match scene {
        Scene::Text => rect(page + 16, 32, 12 * 8, 16),
        Scene::Scroll => rect(0, 16, page, SIZE.1 - 16),
        Scene::Video => rect(SIZE.0 / 6, SIZE.1 / 6, SIZE.0 * 2 / 3, SIZE.1 * 2 / 3),
    };
    let start = Instant::now();
    let (mut number, mut next) = (0u32, start);
    while Instant::now() < end {
        number += 1;
        let place = number as usize % pictures.len();
        let pixels = Arc::make_mut(&mut pictures[place]);
        let values = [number, clicks.0.load(Ordering::SeqCst), scene as u32];
        for (at, value) in values.into_iter().chain(MARK).enumerate() {
            pixels[at * 4..at * 4 + 3].copy_from_slice(&value.to_le_bytes()[..3]);
        }
        let damage = match number {
            1 => vec![rect(0, 0, SIZE.0, SIZE.1)],
            _ => vec![rect(0, 0, 6, 1), area],
        };
        display
            .publish_frame(frame(pictures[place].clone(), damage))
            .unwrap();
        next += TICK;
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
    }
    f64::from(number) / start.elapsed().as_secs_f64()
}

fn frame(pixels: Arc<Vec<u8>>, damage: Vec<Rect>) -> Frame {
    Frame {
        flags: FrameFlags::default(),
        generation: 1,
        width: SIZE.0,
        height: SIZE.1,
        stride: SIZE.0 * 4,
        drm_fourcc: XRGB8888,
        modifier: 0,
        timestamp_ns: 0,
        damage,
        pixels: Pixels::Shm(pixels),
    }
}

/// The processor time of a process, or of the whole computer, in hundredths of a second.
fn ticks(process: Option<u32>) -> u64 {
    let (path, fields) = match process {
        Some(id) => (format!("/proc/{id}/stat"), 11..13),
        None => ("/proc/stat".into(), 0..3),
    };
    let text = std::fs::read_to_string(path).unwrap();
    let line = text.lines().next().unwrap();
    let line = line.rsplit_once(')').map_or(&line[3..], |(_, rest)| rest);
    let fields = line.split_whitespace().collect::<Vec<_>>()[fields].to_vec();
    fields
        .iter()
        .map(|field| field.parse::<u64>().unwrap())
        .sum()
}

fn find_window(connection: &RustConnection, root: u32) -> Option<u32> {
    let tree = connection.query_tree(root).ok()?.reply().ok()?;
    tree.children.into_iter().find_map(|window| {
        let class = connection
            .get_property(false, window, 67u32, 31u32, 0, 64)
            .ok()?
            .reply()
            .ok()?;
        match class.value.starts_with(b"dev.vmlab.viewer") {
            true => Some(window),
            // A window manager puts a frame around it.
            false => find_window(connection, window),
        }
    })
}

fn measure(scene: Scene) {
    let (connection, screen) = x11rb::connect(None).expect("DISPLAY");
    let root = connection.setup().roots[screen].root;
    let folder = tempfile::tempdir().unwrap();
    let socket = folder.path().join("display.sock");
    let clicks = Arc::<Clicks>::default();
    let first = frame(Arc::new(paint(scene, 0)), vec![]);
    let source = Arc::new(Source(Mutex::new(first)));
    let display = DisplayServer::new(source, clicks.clone()).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let native = display.clone();
    std::thread::spawn(move || native.serve(listener, false));

    let log = folder.path().join("log");
    let viewer = ManagedChild::helper(
        Command::new(
            std::env::var_os("VMLAB_VIEWER_TEST_BINARY")
                .unwrap_or_else(|| env!("CARGO_BIN_EXE_vmlab-hv-viewer").into()),
        )
        .arg("--display")
        .arg(&socket)
        // For a viewer that does not know the option.
        .env_remove("WAYLAND_DISPLAY")
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&log).unwrap()),
    )
    .unwrap();
    let limit = Instant::now() + Duration::from_secs(10);
    let window = loop {
        if let Some(window) = find_window(&connection, root) {
            break window;
        }
        let said = std::fs::read_to_string(&log).unwrap();
        assert!(Instant::now() < limit, "no window: {said}");
        std::thread::sleep(Duration::from_millis(20));
    };
    std::thread::sleep(Duration::from_millis(500));
    let size = ConfigureWindowAux::new()
        .x(40)
        .y(60)
        .width(SIZE.0)
        .height(SIZE.1);
    connection.configure_window(window, &size).unwrap();
    connection.flush().unwrap();
    std::thread::sleep(Duration::from_millis(1000));
    let place = connection.get_geometry(window).unwrap().reply().unwrap();
    assert_eq!((u32::from(place.width), u32::from(place.height)), SIZE);
    let at = connection
        .translate_coordinates(window, root, 960, 540)
        .unwrap()
        .reply()
        .unwrap();
    let fake = |kind, detail, (x, y): (i16, i16)| {
        connection
            .xtest_fake_input(kind, detail, x11rb::CURRENT_TIME, root, x, y, 0)
            .unwrap();
        connection.flush().unwrap();
    };
    for shift in [0, 5] {
        fake(MOTION_NOTIFY_EVENT, 0, (at.dst_x + shift, at.dst_y));
    }

    let end = Instant::now() + RUN;
    let painted = {
        let clicks = clicks.clone();
        std::thread::spawn(move || machine(&display, scene, &clicks, end))
    };
    std::thread::sleep(Duration::from_secs(1));
    let start = Instant::now();
    let before = (ticks(Some(viewer.id())), ticks(None));
    let (mut seen, mut last, mut times) = (0, None, Vec::new());
    let mut clicked: Option<(Instant, u32)> = None;
    let mut next = start + CLICKS;
    let is_clicking = std::env::var("VMLAB_VIEWER_SPEED_CLICKS").as_deref() != Ok("off");
    while Instant::now() < end {
        let pixels = connection
            .get_image(ImageFormat::Z_PIXMAP, window, 0, 0, 2, 1, u32::MAX)
            .unwrap()
            .reply()
            .unwrap()
            .data;
        let value = |at: usize| u32::from_le_bytes([pixels[at], pixels[at + 1], pixels[at + 2], 0]);
        if last.replace(value(0)) != Some(value(0)) {
            seen += 1;
        }
        if let Some((when, count)) = clicked {
            if value(4) != count {
                times.push(when.elapsed().as_secs_f64() * 1000.);
                clicked = None;
            }
        } else if is_clicking && Instant::now() >= next {
            clicked = Some((Instant::now(), value(4)));
            fake(BUTTON_PRESS_EVENT, 1, (0, 0));
            fake(BUTTON_RELEASE_EVENT, 1, (0, 0));
            next += CLICKS;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let time = start.elapsed().as_secs_f64();
    let load = |now: u64, before: u64| (now - before) as f64 / time;
    let (own, all) = (ticks(Some(viewer.id())), ticks(None));
    let painted = painted.join().unwrap();
    times.sort_by(f64::total_cmp);
    let median = times.get(times.len() / 2).copied().unwrap_or(f64::NAN);
    println!(
        "{scene:?}: {:.0} pictures/s of {:.0}; click to picture {median:.0} ms ({:.0} to {:.0}, {} clicks, {} open); viewer {:.0} %, computer {:.0} %",
        f64::from(seen) / time,
        painted,
        times.first().unwrap_or(&f64::NAN),
        times.last().unwrap_or(&f64::NAN),
        times.len(),
        u32::from(clicked.is_some()),
        load(own, before.0),
        load(all, before.1),
    );
    print!("{}", std::fs::read_to_string(log).unwrap());
}

#[test]
#[ignore = "it measures, and needs a desktop"]
fn pictures_per_second() {
    for scene in [Scene::Text, Scene::Scroll, Scene::Video] {
        measure(scene);
    }
}

/// What is seen of one scene on the screen.
#[derive(Default)]
struct Seen {
    numbers: std::collections::BTreeMap<u32, Instant>,
    times: Vec<f64>,
}

#[test]
#[ignore = "it measures, and needs the screen of a VM"]
fn on_the_screen() {
    let path = std::env::var_os("VMLAB_VIEWER_SPEED_SCREEN").expect("the display.sock of a VM");
    let capabilities = Capabilities(
        Capabilities::ALL.0
            & !(Capabilities::DMABUF_OK | Capabilities::WINDOWS | Capabilities::CURSOR),
    );
    let client = Client::connect(path, capabilities).unwrap();
    let second = Some(Duration::from_secs(1));
    client.stream().set_read_timeout(second).unwrap();
    let (mut surface, mut place) = (None, None::<(u32, u32)>);
    let mut seen: [Seen; 3] = Default::default();
    let mut clicked: Option<(Instant, u32)> = None;
    let mut next = Instant::now();
    let end = Instant::now() + Duration::from_secs(45);
    while Instant::now() < end {
        // A screen that does not change sends nothing.
        let packet = match client.receive() {
            Ok(packet) => packet,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => continue,
            Err(error) => panic!("{error}"),
        };
        let (id, buffer, seq) = match packet.message {
            Message::SurfaceConfigure {
                width,
                height,
                stride,
                ..
            } => {
                let files: Vec<_> = packet.fds.into_iter().map(std::fs::File::from).collect();
                surface = Some((width, height, stride, files));
                place = None;
                continue;
            }
            Message::FrameReady {
                surface_id,
                buffer,
                seq,
                ..
            } => (surface_id, buffer, seq),
            _ => continue,
        };
        let (width, height, stride, files) = surface.as_ref().unwrap();
        let file = &files[buffer as usize];
        let read = |x: u32, y: u32, count: u32| {
            let mut row = vec![0; count as usize * 4];
            let at = u64::from(y) * u64::from(*stride) + u64::from(x) * 4;
            file.read_exact_at(&mut row, at).unwrap();
            let pixels = row.as_chunks().0.iter();
            pixels
                .map(|[b, g, r, _]| u32::from_le_bytes([*b, *g, *r, 0]))
                .collect::<Vec<_>>()
        };
        let mut values = place.map(|(x, y)| read(x, y, 6));
        if values.as_ref().is_none_or(|values| values[3..] != MARK) {
            place = (0..*height).find_map(|y| {
                let x = read(0, y, *width).windows(3).position(|w| w == MARK)?;
                Some((x.checked_sub(3)? as u32, y))
            });
            values = place.map(|(x, y)| read(x, y, 6));
        }
        client.release(id, buffer, seq).unwrap();
        let (Some(values), Some((x, y))) = (values, place) else {
            continue;
        };
        let now = Instant::now();
        let Some(scene) = seen.get_mut(values[2] as usize) else {
            continue;
        };
        scene.numbers.entry(values[0]).or_insert(now);
        if let Some((when, count)) = clicked {
            if values[1] != count {
                scene.times.push(when.elapsed().as_secs_f64() * 1000.);
                clicked = None;
            } else if when.elapsed() > Duration::from_secs(3) {
                clicked = None;
            }
        } else if now >= next {
            let to = Message::PointerAbs {
                x: x + 300,
                y: y + 400,
                width: *width,
                height: *height,
            };
            client.send(&to).unwrap();
            clicked = Some((Instant::now(), values[1]));
            for mask in [1, 0] {
                client.send(&Message::Buttons { mask }).unwrap();
            }
            next = now + CLICKS;
        }
    }
    for (scene, mut seen) in [Scene::Text, Scene::Scroll, Scene::Video]
        .into_iter()
        .zip(seen)
    {
        // The first second has the start of the window in it.
        let Some(first) = seen.numbers.values().min().copied() else {
            println!("{scene:?}: not seen");
            continue;
        };
        let from = first + Duration::from_secs(1);
        let count = seen.numbers.values().filter(|when| **when > from).count();
        let last = seen.numbers.values().max().copied().unwrap();
        seen.times.sort_by(f64::total_cmp);
        println!(
            "{scene:?} on the screen: {:.0} pictures/s; click to picture {:.0?} ms",
            count as f64 / (last - from).as_secs_f64(),
            seen.times,
        );
    }
}
