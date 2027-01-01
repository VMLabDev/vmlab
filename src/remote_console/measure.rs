//! What a console on a server costs: the time from a key to the changed picture, how
//! old a picture is when the viewer has it, pictures per second, processor time and
//! the data rate. Not part of the test run:
//!
//! ```text
//! cargo test --release --lib remote_console::measure::console -- --ignored --exact --nocapture
//! ```
//!
//! The machine, the server, the client and the viewer are a process each, so the
//! processor time of each is its own. The machine paints and has no guest, and the
//! viewer reads the pictures and has no window. The server has the address
//! 127.0.0.2, so that `tc` can make one wire of each direction. The commands for that
//! and the results are in `docs/plans/server-mode/s4-console.md`.

use std::io::{BufRead as _, BufReader};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt as _, ReadBuf};
use tokio::net::{TcpListener, TcpStream, UnixListener, UnixStream};
use vmlab_hv_display::protocol::XRGB8888;
use vmlab_hv_display::{
    Capabilities, Client, DisplayServer, Frame, FrameFlags, FrameSource, InputSink, Message,
    Pixels, Rect,
};
use vmlab_link::conn::Connection;
use vmlab_link::hello::{Answer, Purpose};
use vmlab_link::key::{KeyPair, PublicKey};
use vmlab_link::mux::{Kind, Side};
use vmlab_link::tls::{Client as TlsClient, Server as TlsServer, ServerKey, tune};

use super::tests::read;
use super::{client, server};
use crate::clientd::Want;
use crate::hvdisplay::Surface;
use crate::hvdisplay::fake::now_ns;

/// The part that this process plays: `<part> <folder> [<scene> <width> <height>]`.
const PART: &str = "VMLAB_CONSOLE_PART";
const SIZES: [(u32, u32); 2] = [(1920, 1080), (3840, 2160)];
const TICK: Duration = Duration::from_nanos(1_000_000_000 / 60);
const WARM: Duration = Duration::from_millis(700);
const RUN: Duration = Duration::from_secs(3);
/// Keys do not fall together with the pictures of the scene.
const KEYS: Duration = Duration::from_millis(47);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scene {
    /// Nothing moves but what a key changes.
    Keys,
    /// One more character in each picture.
    Typing,
    /// 60 % of the width moves up by more than one line.
    Scroll,
    /// 44 % of the screen has another photo each time.
    Video,
}

impl Scene {
    const ALL: [Self; 4] = [Self::Keys, Self::Typing, Self::Scroll, Self::Video];
}

fn random(state: &mut u32) -> u32 {
    *state ^= *state << 13;
    *state ^= *state >> 17;
    *state ^= *state << 5;
    *state
}

/// One character: 8 times 16 pixels with soft edges, the same for the same number.
fn glyph(to: &mut [u8], width: u32, (x, y): (u32, u32), number: u32) {
    let mut state = number.wrapping_mul(2_654_435_761) | 1;
    for dy in 2..14 {
        for dx in 1..7 {
            let ink = match random(&mut state) % 5 {
                0 | 1 => 230,
                2 => 120,
                _ => 30,
            };
            let at = (((y + dy) * width + x + dx) * 4) as usize;
            to[at..at + 4].copy_from_slice(&[ink, ink, ink - 10, 0]);
        }
    }
}

/// A page of words: 90 different characters, some lines shorter than others.
fn text(to: &mut [u8], (width, height): (u32, u32), columns: u32, first_line: u32) {
    for line in 0..height / 16 {
        let mut state = (first_line + line).wrapping_mul(40_503) | 1;
        let length = 20 + random(&mut state) % (columns / 8 - 24);
        for column in 0..length {
            let number = random(&mut state) % 90;
            if number > 12 {
                glyph(to, width, (column * 8, line * 16), number);
            }
        }
    }
}

/// The pictures of a scene, which are shown in turn, and what changes in each.
fn paint(scene: Scene, (width, height): (u32, u32)) -> (Vec<Arc<Vec<u8>>>, Rect) {
    let mut desk = [30, 30, 30, 0].repeat((width * height) as usize);
    let page = width * 6 / 10;
    text(&mut desk, (width, height), page, 0);
    let area = match scene {
        Scene::Keys | Scene::Typing => Rect {
            x: page,
            y: 32,
            width: 0,
            height: 16,
        },
        Scene::Scroll => Rect {
            x: 0,
            y: 0,
            width: page,
            height,
        },
        Scene::Video => Rect {
            x: width / 6,
            y: height / 6,
            width: width * 2 / 3,
            height: height * 2 / 3,
        },
    };
    let pictures = (0..12u32).map(|step| {
        let mut picture = match scene {
            Scene::Scroll => [30, 30, 30, 0].repeat((width * height) as usize),
            _ => desk.clone(),
        };
        match scene {
            Scene::Keys => {}
            Scene::Typing => {
                for column in 0..step {
                    glyph(
                        &mut picture,
                        width,
                        (page + 16 + column * 8, 32),
                        column + 13,
                    );
                }
            }
            Scene::Scroll => text(&mut picture, (width, height), page, step * 3),
            Scene::Video => {
                // Soft areas that move, with the noise of a camera.
                let mut state = step + 1;
                for y in area.y..area.y + area.height {
                    for x in area.x..area.x + area.width {
                        let soft = |n: u32| (((x + step * n) / 9 + (y + step * 3) / 7) % 200) as u8;
                        let noise = (random(&mut state) % 6) as u8;
                        let at = ((y * width + x) * 4) as usize;
                        let pixel = [soft(5) + noise, soft(8) + noise, soft(2) + noise, 0];
                        picture[at..at + 4].copy_from_slice(&pixel);
                    }
                }
            }
        }
        // No time and no keys yet.
        picture[..16].fill(0);
        Arc::new(picture)
    });
    (pictures.collect(), area)
}

// ---- The machine ---------------------------------------------------------

struct Source(Mutex<Frame>);

impl FrameSource for Source {
    fn frame(&self) -> std::io::Result<Frame> {
        Ok(self.0.lock().unwrap().clone())
    }

    fn readback(&self, _: &Frame) -> std::io::Result<Vec<u8>> {
        unreachable!("the pictures are in memory")
    }
}

/// Counts the keys.
#[derive(Default)]
struct Keys(Mutex<u64>, Condvar);

struct Sink(Arc<Keys>);

impl InputSink for Sink {
    fn input(&self, message: Message) {
        if let Message::Key { down: true, .. } = message {
            *self.0.0.lock().unwrap() += 1;
            self.0.1.notify_all();
        }
    }
}

/// Paints 60 pictures a second, and one more at once for each key. The first pixels
/// have the time and the number of keys.
fn machine(folder: &Path, scene: Scene, (width, height): (u32, u32)) {
    let (mut pictures, area) = paint(scene, (width, height));
    let frame = |pixels: &Arc<Vec<u8>>, damage| Frame {
        flags: FrameFlags::default(),
        generation: 1,
        width,
        height,
        stride: width * 4,
        drm_fourcc: XRGB8888,
        modifier: 0,
        timestamp_ns: now_ns(),
        damage,
        pixels: Pixels::Shm(pixels.clone()),
    };
    let whole = Rect {
        x: 0,
        y: 0,
        width,
        height,
    };
    let first = Arc::new(pictures[0].to_vec());
    let source = Arc::new(Source(Mutex::new(frame(&first, vec![whole]))));
    let keys = Arc::<Keys>::default();
    let display = DisplayServer::new(source, Arc::new(Sink(keys.clone()))).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(folder.join("machine.sock")).unwrap();
    let native = display.clone();
    std::thread::spawn(move || native.serve(listener, false));
    println!("\nready");
    let stamp = Rect {
        x: 0,
        y: 0,
        width: 4,
        height: 1,
    };
    let (mut step, mut next, mut seen) = (0, Instant::now() + TICK, 0);
    loop {
        let wait = match scene {
            Scene::Keys => Duration::from_secs(60),
            _ => next.saturating_duration_since(Instant::now()),
        };
        let count = {
            let guard = keys.0.lock().unwrap();
            let waited = keys
                .1
                .wait_timeout_while(guard, wait, |count| *count == seen);
            *waited.unwrap().0
        };
        if count == seen {
            next += TICK;
        }
        seen = count;
        step += 1;
        let damage = match scene {
            Scene::Keys => vec![stamp],
            Scene::Typing => {
                let line = Rect {
                    x: area.x + 16,
                    width: 12 * 8,
                    ..area
                };
                vec![stamp, line]
            }
            _ => vec![stamp, area],
        };
        let place = step % pictures.len();
        // Nobody has the one from 12 steps ago any more, so this copies nothing.
        let pixels = Arc::make_mut(&mut pictures[place]);
        pixels[..8].copy_from_slice(&now_ns().to_le_bytes());
        pixels[8..16].copy_from_slice(&count.to_le_bytes());
        display
            .publish_frame(frame(&pictures[place], damage))
            .unwrap();
    }
}

// ---- The server ----------------------------------------------------------

/// Counts what is written to the client, before TLS.
struct Counted<S>(S, Arc<AtomicU64>);

impl<S: AsyncRead + Unpin> AsyncRead for Counted<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        to: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, to)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Counted<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let written = Pin::new(&mut self.0).poll_write(cx, data);
        if let Poll::Ready(Ok(count)) = &written {
            self.1.fetch_add(*count as u64, Ordering::Relaxed);
        }
        written
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

async fn serve(folder: PathBuf) {
    let listener = TcpListener::bind("127.0.0.2:0").await.unwrap();
    std::fs::write(
        folder.join("address"),
        listener.local_addr().unwrap().to_string(),
    )
    .unwrap();
    let key = KeyPair::load_or_create(&folder.join("server")).unwrap();
    println!("\nready");
    let tls = TlsServer::new(&key, Arc::new(|_: PublicKey| true));
    let (stream, _) = listener.accept().await.unwrap();
    tune(&stream).unwrap();
    let mut stream = tls.accept(stream).await.unwrap().stream;
    stream.write_all(&[Answer::Yes.byte()]).await.unwrap();
    stream.flush().await.unwrap();
    let count = Arc::<AtomicU64>::default();
    let connection = Connection::start(Counted(stream, count.clone()), Side::Server);
    let bytes = folder.join("bytes");
    tokio::spawn(async move {
        loop {
            std::fs::write(&bytes, count.load(Ordering::Relaxed).to_le_bytes()).unwrap();
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    while let Some(incoming) = connection.next().await {
        let socket = folder.join("machine.sock");
        tokio::spawn(async move {
            if incoming.kind() == Kind::Picture {
                let machine = server::connect_picture(&socket).await.unwrap();
                let _ = server::serve_picture(incoming.accept(), machine).await;
            } else {
                let machine = server::connect_input(&socket).await.unwrap();
                let _ = server::serve_input(incoming.accept(), machine).await;
            }
        });
    }
}

// ---- The client ----------------------------------------------------------

/// The helper with the client program, whose sockets between them are here too.
async fn show(folder: PathBuf) {
    let key = KeyPair::load_or_create(&folder.join("client")).unwrap();
    let server = KeyPair::load_or_create(&folder.join("server")).unwrap();
    let address = std::fs::read_to_string(folder.join("address")).unwrap();
    let address: SocketAddr = address.parse().unwrap();
    let stream = TcpStream::connect(address).await.unwrap();
    tune(&stream).unwrap();
    let tls = TlsClient::new(&key, ServerKey::Key(server.public()));
    let (stream, _) = tls.connect(stream, Purpose::Connect, b"").await.unwrap();
    let connection = Connection::start(stream, Side::Client);
    let listener = UnixListener::bind(folder.join("viewer.sock")).unwrap();
    println!("\nready");
    let open = async |want| {
        let kind = match want {
            Want::Picture(_) => Kind::Picture,
            _ => Kind::Input,
        };
        let channel = connection.open(kind, b"web/a").await?;
        let (here, there) = UnixStream::pair()?;
        tokio::spawn(crate::clientd::carry(here, channel));
        Ok(there)
    };
    client::serve(listener, "web/a", open).await.unwrap();
}

#[test]
#[ignore = "a part of `console`, which starts it"]
fn part() {
    let Ok(part) = std::env::var(PART) else {
        return;
    };
    let words: Vec<_> = part.split(' ').collect();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    match words[..] {
        ["machine", folder, scene, width, height] => {
            let scene = Scene::ALL[scene.parse::<usize>().unwrap()];
            let size = (width.parse().unwrap(), height.parse().unwrap());
            machine(Path::new(folder), scene, size);
        }
        ["server", folder] => runtime.block_on(serve(folder.into())),
        ["client", folder] => runtime.block_on(show(folder.into())),
        _ => panic!("{part}"),
    }
}

// ---- The viewer, which measures ------------------------------------------

struct Part(Child);

impl Drop for Part {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Part {
    fn start(part: &str) -> Self {
        let mut child = Command::new(std::env::current_exe().unwrap());
        child
            .args(["--ignored", "--exact", "--nocapture"])
            .arg("remote_console::measure::part")
            .env(PART, part)
            .stdout(Stdio::piped());
        let mut child = Self(child.spawn().unwrap());
        let mut lines = BufReader::new(child.0.stdout.take().unwrap()).lines();
        assert!(lines.any(|line| line.unwrap() == "ready"), "{part} ended");
        child
    }

    /// Processor time of all its threads, in and out of the kernel.
    fn time(&self) -> Duration {
        let stat = std::fs::read_to_string(format!("/proc/{}/stat", self.0.id())).unwrap();
        let after_name = &stat[stat.rfind(')').unwrap() + 2..];
        let field = |n: usize| -> u64 { after_name.split(' ').nth(n).unwrap().parse().unwrap() };
        // `CLK_TCK` is 100 on each architecture that vmlab runs on.
        Duration::from_millis((field(11) + field(12)) * 10)
    }
}

/// The median and the value that 95 % stay below, in milliseconds.
fn spread(mut times: Vec<f64>) -> String {
    times.sort_by(f64::total_cmp);
    let at = |part: f64| times[((times.len() - 1) as f64 * part) as usize];
    match times.len() {
        0 => "none".into(),
        _ => format!("{:.1} ({:.1})", at(0.5), at(0.95)),
    }
}

fn measure(scene: Scene, (width, height): (u32, u32)) {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().display();
    let number = Scene::ALL.iter().position(|other| *other == scene).unwrap();
    let _machine = Part::start(&format!("machine {path} {number} {width} {height}"));
    let server = Part::start(&format!("server {path}"));
    let helper = Part::start(&format!("client {path}"));
    let wanted = Capabilities::FRAMES | Capabilities::CURSOR | Capabilities::INPUT;
    let socket = folder.path().join("viewer.sock");
    let viewer = Arc::new(Client::connect(socket, Capabilities(wanted)).unwrap());

    // When each key was pressed.
    let pressed = Arc::new(Mutex::new(Vec::new()));
    let keyboard = (viewer.clone(), pressed.clone());
    std::thread::spawn(move || {
        for down in [true, false].into_iter().cycle() {
            if down {
                std::thread::sleep(KEYS);
                keyboard.1.lock().unwrap().push(Instant::now());
            }
            let qcode = "a".into();
            if keyboard.0.send(&Message::Key { qcode, down }).is_err() {
                return;
            }
        }
    });

    let bytes = || {
        let read = std::fs::read(folder.path().join("bytes")).unwrap();
        read.try_into().map_or(0, u64::from_le_bytes)
    };
    let start = Instant::now() + WARM;
    let mut before = None;
    let mut surface = None;
    let (mut keys, mut ages, mut pictures, mut seen) = (Vec::new(), Vec::new(), 0, 0);
    while start.elapsed() < RUN {
        let packet = viewer.receive().unwrap();
        let (surface_id, buffer, seq, damage) = match packet.message {
            message @ Message::SurfaceConfigure { .. } => {
                surface = Some(Surface::configure(&message, packet.fds).unwrap());
                continue;
            }
            Message::FrameReady {
                surface_id,
                buffer,
                seq,
                damage,
                ..
            } => (surface_id, buffer, seq, damage),
            _ => continue,
        };
        let surface = surface.as_ref().unwrap();
        for area in damage {
            let (place, size) = ((area.x, area.y), (area.width, area.height));
            read(surface, buffer, place, size);
        }
        let stamp = read(surface, buffer, (0, 0), (4, 1));
        let (time, count) = stamp.split_at(8);
        let time = u64::from_le_bytes(time.try_into().unwrap());
        let count = u64::from_le_bytes(count.try_into().unwrap()) as usize;
        viewer.release(surface_id, buffer, seq).unwrap();
        let is_measured = Instant::now() >= start;
        if is_measured {
            before.get_or_insert_with(|| (Instant::now(), server.time(), helper.time(), bytes()));
            pictures += 1;
            ages.push(now_ns().saturating_sub(time) as f64 / 1e6);
            let pressed = pressed.lock().unwrap();
            keys.extend((seen..count).map(|key| pressed[key].elapsed().as_secs_f64() * 1e3));
        }
        seen = count;
    }
    let (from, server_time, helper_time, sent) = before.unwrap();
    let seconds = from.elapsed().as_secs_f64();
    let load = |now: Duration, then: Duration| (now - then).as_secs_f64() / seconds * 100.0;
    println!(
        "| {width}x{height} {scene:?} | {} | {} | {:.0} | {:.0} % | {:.0} % | {:.1} |",
        spread(keys),
        spread(ages),
        f64::from(pictures) / seconds,
        load(server.time(), server_time),
        load(helper.time(), helper_time),
        (bytes() - sent) as f64 * 8.0 / 1e6 / seconds,
    );
    let _ = viewer.stream().shutdown(std::net::Shutdown::Both);
}

#[test]
#[ignore = "it measures, and needs a release build"]
fn console() {
    println!(
        "\n| Picture | Key to picture, ms | Age, ms | Pictures/s | Server | Client | Mbit/s |"
    );
    println!("|---|---|---|---|---|---|---|");
    for size in SIZES {
        for scene in Scene::ALL {
            measure(scene, size);
        }
    }
}

/// What the packer of the sound saves, for files with 48 kHz stereo 16 bit samples in
/// the folder `VMLAB_SOUND_FILES`:
///
/// ```text
/// cargo test --release --lib remote_console::measure::sound_sizes -- --ignored --exact --nocapture
/// ```
#[test]
#[ignore = "a measurement"]
fn sound_sizes() {
    use super::message::{SoundPacker, decode_sound};

    /// 5 ms, which is near to what the sound cards of vmlab-hv play at once.
    const PIECE: usize = 240 * 4;
    let folder = std::env::var_os("VMLAB_SOUND_FILES").expect("VMLAB_SOUND_FILES");
    println!("| Sound | kbit/s | To pack, µs | To unpack, µs |\n|---|---:|---:|---:|");
    for file in std::fs::read_dir(folder).unwrap() {
        let path = file.unwrap().path();
        if path.extension().is_none_or(|extension| extension != "pcm") {
            continue;
        }
        let mut packer = SoundPacker::new().unwrap();
        let pcm = std::fs::read(&path).unwrap();
        let pieces = pcm.as_chunks::<PIECE>().0.iter().map(|pcm| Message::Sound {
            time_ns: 1,
            stream: 1,
            rate: 48_000,
            channels: 2,
            encoding: vmlab_hv_display::SoundEncoding::S16Le,
            pcm: pcm.to_vec(),
        });
        let pieces: Vec<_> = pieces.collect();
        let start = Instant::now();
        let packed: Vec<_> = pieces.iter().map(|p| packer.encode(p).unwrap()).collect();
        let to_pack = start.elapsed() / pieces.len() as u32;
        let start = Instant::now();
        for (bytes, piece) in packed.iter().zip(&pieces) {
            assert_eq!(decode_sound(bytes).unwrap(), *piece);
        }
        let to_unpack = start.elapsed() / pieces.len() as u32;
        let bits = packed.iter().map(|bytes| bytes.len() * 8).sum::<usize>();
        println!(
            "| {} | {:.0} | {:.1} | {:.1} |",
            path.file_stem().unwrap().display(),
            bits as f64 / (pieces.len() as f64 * 0.005) / 1000.0,
            to_pack.as_secs_f64() * 1e6,
            to_unpack.as_secs_f64() * 1e6,
        );
    }
}
