use std::os::unix::fs::FileExt as _;
use std::os::unix::net::UnixStream as StdStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::AsyncWriteExt as _;
use tokio::net::{UnixListener, UnixStream};
use tokio::time::{sleep, timeout};
use vmlab_hv_display::{Capabilities, Client, Cursor, FrameFlags, Message, Rect, SoundEncoding};
use vmlab_link::conn::{Connection, send_message};
use vmlab_link::mux::{Kind, Side};

use super::message::{
    CODECS, Clip, FromClient, FromServer, Packer, SoundPacker, decode_input, decode_sound,
    decode_state, encode_display,
};
use super::picture::{BLOCK, Marks, Receiver, Sender, Size};
use super::{client, server, sound};
use crate::clientd::Want;
use crate::hvdisplay::Surface;
use crate::hvdisplay::fake::{self, FakeDisplay, pattern};

fn whole(width: u32, height: u32) -> Vec<Rect> {
    vec![Rect {
        x: 0,
        y: 0,
        width,
        height,
    }]
}

// ---- Messages ------------------------------------------------------------

#[test]
fn a_message_of_a_picture_has_these_bytes() {
    assert_eq!(
        FromClient::Start { codecs: 3 }.encode(),
        [1, 3, 0, 0, 0],
        "the design has them"
    );
    assert_eq!(FromClient::Shown(258).encode(), [2, 2, 1, 0, 0, 0, 0, 0, 0]);
    assert_eq!(FromServer::Start { codecs: 0 }.encode(), [1, 0, 0, 0, 0]);
    let size = Size::new(1920, 1080).unwrap();
    assert_eq!(
        FromServer::Size(size).encode(),
        [2, 128, 7, 0, 0, 56, 4, 0, 0]
    );
    let flags = FrameFlags(FrameFlags::PLACEHOLDER);
    assert_eq!(FromServer::End { flags }.encode(), [5, 1, 0]);
    let mut packer = Packer::new().unwrap();
    assert!(packer.add(3, 2, &[0; 16]).unwrap().is_none());
    let blocks = packer.finish().unwrap();
    assert_eq!(blocks[..5], [3, 3, 0, 2, 0]);
    let len = u32::from_le_bytes(blocks[5..9].try_into().unwrap());
    assert_eq!(blocks.len(), 9 + len as usize);
    assert_eq!(blocks[9..13], [0x28, 0xb5, 0x2f, 0xfd], "one zstd frame");
}

#[test]
fn a_message_for_the_clipboard_has_these_bytes() {
    let messages = [
        (Clip::Get, &[1][..]),
        (Clip::Text(b"a\xc3"), &[2, b'a', 0xc3]),
        (Clip::End, &[3]),
        (Clip::Failed("no"), &[4, b'n', b'o']),
    ];
    for (message, bytes) in messages {
        assert_eq!(message.encode(), bytes);
        assert_eq!(Clip::decode(bytes).unwrap(), message);
    }
    for wrong in [&[][..], &[0], &[1, 0], &[3, 0], &[4, 0xc3], &[5]] {
        assert!(Clip::decode(wrong).is_err(), "{wrong:?}");
    }
}

#[test]
fn a_piece_of_sound_goes_out_as_it_is_or_packed() {
    let sound = |pcm: Vec<u8>| Message::Sound {
        time_ns: 7,
        stream: 1,
        rate: 48_000,
        channels: 2,
        encoding: SoundEncoding::S16Le,
        pcm,
    };
    let mut packer = SoundPacker::new().unwrap();
    // No two of these bytes follow each other twice.
    let noise = (0..=255u8).flat_map(|n| [n, n.wrapping_mul(73) ^ 0x5a]);
    let noisy = sound(noise.collect());
    let bytes = packer.encode(&noisy).unwrap();
    assert_eq!(bytes, [&[1][..], &noisy.encode().unwrap()].concat());
    assert_eq!(decode_sound(&bytes).unwrap(), noisy);
    let silent = sound(vec![0; 1920]);
    let bytes = packer.encode(&silent).unwrap();
    assert_eq!(bytes[..5], [2, 0x28, 0xb5, 0x2f, 0xfd], "one zstd frame");
    assert!(bytes.len() < 64, "{}", bytes.len());
    assert_eq!(decode_sound(&bytes).unwrap(), silent);

    // V12 holds here too: nobody unpacks more than a piece can have.
    let large = sound(vec![0; 1 << 20]);
    assert!(packer.encode(&large).is_err());
    let bomb = zstd::bulk::compress(&large.encode().unwrap(), 1).unwrap();
    for wrong in [
        &[][..],
        &[0],
        &[1],
        &[2],
        &[2, 1, 2],
        &[&[2][..], &bomb].concat(),
    ] {
        assert!(decode_sound(wrong).is_err(), "{} bytes", wrong.len());
    }
}

/// Each picture of a server that breaks a rule, and nothing of it is taken.
#[test]
fn v12_a_block_is_checked_before_it_is_unpacked() {
    let size = Size::new(100, 70).unwrap();
    let blocks = |list: &[(u32, u32, usize)]| {
        let mut packer = Packer::new().unwrap();
        for (column, row, len) in list {
            packer.add(*column, *row, &vec![1; *len]).unwrap();
        }
        packer.finish().unwrap()
    };
    let (full, right, corner) = (64 * 64 * 4, 36 * 64 * 4, 36 * 6 * 4);
    let good = blocks(&[(0, 0, full), (1, 0, right), (1, 1, corner)]);
    let refused = |message: &[u8]| {
        let mut receiver = Receiver::new().unwrap();
        receiver.take(&FromServer::Size(size).encode()).unwrap();
        receiver.take(message).map(|_| ()).unwrap_err().to_string()
    };
    let mut receiver = Receiver::new().unwrap();
    assert!(receiver.take(&good).is_err(), "a block without a size");
    receiver.take(&FromServer::Size(size).encode()).unwrap();
    assert!(receiver.take(&good).unwrap().is_none());

    for (list, why) in [
        (&[(2, 0, full)][..], "outside"),
        (&[(0, 2, full)], "outside"),
        (&[(65535, 65535, full)], "outside"),
        (&[(0, 0, full), (0, 0, full)], "order"),
        (&[(1, 0, right), (0, 0, full)], "order"),
        (&[(0, 1, 64 * 6 * 4), (0, 0, full)], "order"),
        (&[(0, 0, full - 1)], "another size"),
        (&[(0, 0, full + 1)], "another size"),
        (&[(1, 1, full)], "another size"),
        (&[(0, 0, 200 << 20)], "another size"),
    ] {
        let error = refused(&blocks(list));
        assert!(error.contains(why), "{list:?}: {error}");
    }
    assert!(refused(&good[..good.len() - 1]).contains("cut off"));
    // A frame that says the right size and has more after it.
    let mut longer = blocks(&[(0, 0, full)]);
    let second = longer[9..].to_vec();
    longer.extend_from_slice(&second);
    let len = (longer.len() - 9) as u32;
    longer[5..9].copy_from_slice(&len.to_le_bytes());
    refused(&longer);
    // An area with a codec, which nobody has yet.
    assert!(refused(&[4, 0, 0]).contains("codec"));
    for size in [(0, 1), (1, 0), (16385, 1), (16384, 16384)] {
        assert!(Size::new(size.0, size.1).is_none(), "{size:?}");
        let sizes = [size.0.to_le_bytes(), size.1.to_le_bytes()].concat();
        refused(&[&[2][..], &sizes].concat());
    }
    assert!(Size::new(16384, 4096).is_some());
}

#[test]
fn each_direction_takes_only_its_display_messages() {
    let key = Message::Key {
        qcode: "ret".into(),
        down: true,
    };
    let lamps = Message::LedState { mask: 2 };
    let bytes = |message: &Message| encode_display(message).unwrap();
    assert_eq!(decode_input(&bytes(&key)).unwrap(), key);
    assert_eq!(decode_state(&bytes(&lamps)).unwrap(), lamps);
    assert!(decode_input(&bytes(&lamps)).is_err());
    assert!(decode_state(&bytes(&key)).is_err());
    let release = Message::Release {
        surface_id: 1,
        buffer: 0,
        seq: 1,
    };
    assert!(decode_input(&bytes(&release)).is_err());

    // The largest cursor goes through one message, also when it packs badly.
    let shape = |argb| Message::CursorShape {
        width: 512,
        height: 512,
        hot_x: 0,
        hot_y: 0,
        argb,
    };
    let drawn = (0..512 * 512).flat_map(|n: u32| [(n / 512) as u8, (n % 512) as u8, 9, 255]);
    let cursor = shape(drawn.collect());
    let packed = bytes(&cursor);
    assert!(packed.len() < 1 << 20, "{}", packed.len());
    assert_eq!(decode_state(&packed).unwrap(), cursor);
    // One that says it is larger than a cursor can be is not unpacked.
    let bomb = zstd::bulk::compress(&vec![0; 64 << 20], 1).unwrap();
    let error = decode_state(&[&[2][..], &bomb].concat()).unwrap_err();
    assert!(error.to_string().contains("too large"), "{error}");
}

// ---- Pictures ------------------------------------------------------------

/// Sends one picture and gives the messages of it.
fn sent(sender: &mut Sender, marks: &Marks, pixels: &[u8], stride: usize) -> Vec<Vec<u8>> {
    let messages = Mutex::new(Vec::new());
    let send = |message| {
        messages.lock().unwrap().push(message);
        Ok(())
    };
    let is_picture = sender.send(marks, pixels, stride, FrameFlags(0), send);
    let messages = messages.into_inner().unwrap();
    assert_eq!(is_picture.unwrap(), !messages.is_empty());
    messages
}

#[test]
fn v1_only_the_blocks_that_changed_are_sent() {
    let size = Size::new(1000, 700).unwrap();
    let mut pixels = pattern(1000, 700);
    let (mut sender, mut receiver) = (Sender::new(), Receiver::new().unwrap());
    let all = Marks::new(size, true);
    let mut check = |marks: &Marks, pixels: &[u8]| {
        let messages = sent(&mut sender, marks, pixels, size.stride());
        let mut changed = None;
        for message in &messages {
            assert!(changed.is_none(), "the mark is on the last message");
            if let Some(picture) = receiver.take(message).unwrap() {
                assert!(picture.pixels() == pixels);
                changed = Some(picture.changed.areas());
            }
        }
        changed
    };
    // A picture that is new has all blocks, which are 16 beside each other.
    let first = check(&Marks::new(size, false), &pixels).unwrap();
    assert_eq!(first.len(), 11);
    assert_eq!((first[0].width, first[10].height), (1000, 60));

    let at = (300 * 1000 + 999) * 4;
    pixels[at] ^= 1;
    let corner = Rect {
        x: 15 * BLOCK,
        y: 4 * BLOCK,
        width: 40,
        height: 64,
    };
    assert_eq!(check(&all, &pixels).unwrap(), [corner]);
    // The machine says that all changed, and nothing did.
    assert_eq!(check(&all, &pixels), None);

    // Two blocks beside each other, one in another row, and what is not marked is
    // not looked at.
    for (x, y) in [(70, 70), (130, 80), (500, 600), (900, 10)] {
        pixels[(y * 1000 + x) * 4 + 1] ^= 1;
    }
    let mut marks = Marks::new(size, false);
    for (x, y) in [(70, 70), (130, 80), (500, 600)] {
        let pixel = Rect {
            x,
            y,
            width: 1,
            height: 1,
        };
        marks.add(pixel);
    }
    marks.add(Rect {
        x: 1000,
        y: 0,
        width: 9,
        height: 9,
    });
    let messages = sent(&mut sender, &marks, &pixels, size.stride());
    let mut places = Vec::new();
    for message in &messages {
        if let FromServer::Blocks(blocks) = FromServer::decode(message).unwrap() {
            let blocks = super::message::blocks(size, blocks).unwrap();
            places.extend(blocks.iter().map(|(place, _)| (place.column, place.row)));
        }
    }
    assert_eq!(places, [(1, 1), (2, 1), (7, 9)]);
}

/// Noise does not pack, so a large picture has to go out in many messages.
#[test]
fn v4_a_large_picture_takes_several_messages() {
    let size = Size::new(1920, 1080).unwrap();
    let mut state = 1u32;
    let noise = std::iter::repeat_with(|| {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 24) as u8
    });
    let stride = size.stride() + 100;
    let pixels: Vec<u8> = noise.take(stride * 1080).collect();
    let marks = Marks::new(size, true);
    let messages = sent(&mut Sender::new(), &marks, &pixels, stride);
    assert!(messages.len() > 20, "{}", messages.len());
    let limit = vmlab_link::limits::MESSAGE;
    assert!(messages.iter().all(|message| message.len() <= limit));
    let mut receiver = Receiver::new().unwrap();
    let (last, before) = messages.split_last().unwrap();
    for message in before {
        assert!(receiver.take(message).unwrap().is_none());
    }
    let picture = receiver.take(last).unwrap().unwrap();
    let rows = pixels.chunks(stride).map(|row| &row[..size.stride()]);
    assert!(rows.flatten().eq(picture.pixels()));
}

// ---- Both ends -----------------------------------------------------------

/// The helper of a viewer, in a runtime of its own until this is dropped.
pub(crate) struct Helper {
    folder: tempfile::TempDir,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// A machine and the helper of its viewer, with a connection for each channel.
pub(super) struct Console {
    pub display: FakeDisplay,
    /// The channels open while this is set.
    is_there: Arc<AtomicBool>,
    helper: Helper,
}

/// One channel of its own connection, as the client program would give it.
async fn channel(display: PathBuf, want: Want) -> anyhow::Result<UnixStream> {
    let (near, far) = UnixStream::pair()?;
    let server_side = Connection::start(far, Side::Server);
    let kind = match want {
        Want::Picture(_) => Kind::Picture,
        _ => Kind::Input,
    };
    let machine = match kind {
        Kind::Picture => server::connect_picture(&display).await?,
        _ => server::connect_input(&display).await?,
    };
    tokio::spawn(async move {
        let channel = server_side.next().await.unwrap().accept();
        let _ = match kind {
            Kind::Picture => server::serve_picture(channel, machine).await,
            _ => server::serve_input(channel, machine).await,
        };
        // The connection ends with it, but what was written still goes out.
        sleep(Duration::from_millis(100)).await;
    });
    let connection = Connection::start(near, Side::Client);
    let mut channel = connection.open(kind, b"web/a").await?;
    let (mut here, there) = UnixStream::pair()?;
    tokio::spawn(async move {
        let _connection = connection;
        crate::vnc_auth::carry(&mut here, &mut channel).await;
    });
    Ok(there)
}

impl Console {
    pub fn new(width: u32, height: u32) -> Self {
        let display = fake::spawn(width, height);
        let is_there = Arc::new(AtomicBool::new(true));
        let (path, open) = (display.path.clone(), is_there.clone());
        let helper = Helper::new(async move |want| match open.load(Ordering::SeqCst) {
            true => channel(path.clone(), want).await,
            false => anyhow::bail!("the server is away"),
        });
        Self {
            display,
            is_there,
            helper,
        }
    }

    async fn viewer(&self) -> Viewer {
        self.helper.viewer().await
    }
}

impl Helper {
    /// It shows the machine `web/a`, whose channels come from `open`.
    pub fn new(open: impl AsyncFn(Want) -> anyhow::Result<UnixStream> + Send + 'static) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let socket = folder.path().join("display.sock");
        let (stop, stopped) = tokio::sync::oneshot::channel();
        let (ready, is_ready) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            let runtime = tokio::runtime::Runtime::new().unwrap();
            runtime.block_on(async {
                let listener = UnixListener::bind(&socket).unwrap();
                let sounds = UnixListener::bind(socket.with_file_name("sound.sock")).unwrap();
                ready.send(()).unwrap();
                tokio::select! {
                    end = client::serve(listener, "web/a", &open) => panic!("{end:?}"),
                    end = sound::serve(sounds, "web/a", &open) => panic!("{end:?}"),
                    _ = stopped => {}
                }
            });
        });
        is_ready.recv().unwrap();
        Self {
            folder,
            stop: Some(stop),
            thread: Some(thread),
        }
    }

    pub async fn viewer(&self) -> Viewer {
        let socket = self.folder.path().join("display.sock");
        let connected = tokio::task::spawn_blocking(move || Viewer::connect(&socket));
        timeout(Duration::from_secs(30), connected)
            .await
            .unwrap()
            .unwrap()
    }

    /// A connection of the viewer for sound or for the microphone.
    pub async fn sound(&self, capabilities: u32) -> std::io::Result<Arc<Client>> {
        let socket = self.folder.path().join("sound.sock");
        let connect = move || {
            let stream = StdStream::connect(socket)?;
            stream.set_read_timeout(Some(Duration::from_secs(20)))?;
            Client::from_stream(stream, Capabilities(capabilities)).map(Arc::new)
        };
        tokio::task::spawn_blocking(connect).await.unwrap()
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        self.stop.take();
        let ended = self.thread.take().unwrap().join();
        assert!(ended.is_ok() || std::thread::panicking());
    }
}

/// The pixels of a part of this buffer, row by row.
pub(super) fn read(
    surface: &Surface,
    buffer: u32,
    (x, y): (u32, u32),
    (width, height): (u32, u32),
) -> Vec<u8> {
    let mut pixels = vec![0; (width * height * 4) as usize];
    for (row, line) in (y..).zip(pixels.chunks_exact_mut((width * 4) as usize)) {
        let offset = u64::from(row) * u64::from(surface.stride) + u64::from(x) * 4;
        let file = &surface.buffers[buffer as usize];
        file.read_exact_at(line, offset).unwrap();
    }
    pixels
}

/// The viewer without a window.
pub(crate) struct Viewer {
    pub client: Client,
    surface: Option<Surface>,
}

/// A picture that the viewer has not released.
pub(crate) struct Seen {
    surface: u64,
    buffer: u32,
    seq: u64,
    flags: FrameFlags,
    damage: Vec<Rect>,
    size: (u32, u32),
    pixels: Vec<u8>,
}

impl Viewer {
    fn connect(socket: &Path) -> Self {
        let wanted = Capabilities(Capabilities::ALL.0 & !Capabilities::WINDOWS);
        loop {
            let stream = StdStream::connect(socket).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(20)))
                .unwrap();
            if let Ok(client) = Client::from_stream(stream, wanted) {
                assert!(!client.capabilities.has(Capabilities::DMABUF_OK));
                assert!(client.capabilities.has(Capabilities::INPUT));
                return Self {
                    client,
                    surface: None,
                };
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// The next message, or the next picture with all of its pixels.
    fn next(&mut self) -> Result<Seen, Message> {
        loop {
            let packet = self.client.receive().unwrap();
            match packet.message {
                message @ Message::SurfaceConfigure { .. } => {
                    self.surface = Some(Surface::configure(&message, packet.fds).unwrap());
                }
                Message::FrameReady {
                    surface_id,
                    buffer,
                    seq,
                    flags,
                    damage,
                    ..
                } => {
                    let surface = self.surface.as_ref().unwrap();
                    assert_eq!(surface.id, surface_id);
                    let (width, height) = (surface.width, surface.height);
                    let pixels = read(surface, buffer, (0, 0), (width, height));
                    return Ok(Seen {
                        surface: surface_id,
                        buffer,
                        seq,
                        flags,
                        damage,
                        size: (width, height),
                        pixels,
                    });
                }
                message => return Err(message),
            }
        }
    }

    fn picture(&mut self) -> Seen {
        loop {
            if let Ok(seen) = self.next() {
                return seen;
            }
        }
    }

    fn release(&self, seen: &Seen) {
        self.client
            .release(seen.surface, seen.buffer, seen.seq)
            .unwrap();
    }

    /// Shows pictures until this one is there.
    pub fn until(&mut self, pixels: &[u8]) -> Seen {
        loop {
            let seen = self.picture();
            self.release(&seen);
            if seen.pixels == pixels {
                return seen;
            }
        }
    }
}

/// Runs the viewer on a thread of its own, because it blocks.
pub(crate) async fn with<T: Send + 'static>(
    mut viewer: Viewer,
    work: impl FnOnce(&mut Viewer) -> T + Send + 'static,
) -> (Viewer, T) {
    let done = tokio::task::spawn_blocking(move || {
        let result = work(&mut viewer);
        (viewer, result)
    });
    timeout(Duration::from_secs(30), done)
        .await
        .expect("the viewer waits for too long")
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_viewer_shows_the_same_pictures_as_the_machine() {
    let console = Console::new(300, 200);
    let viewer = console.viewer().await;
    let mut pixels = pattern(300, 200);
    let expected = pixels.clone();
    let (viewer, first) = with(viewer, move |viewer| viewer.until(&expected)).await;
    assert_eq!(first.damage, whole(300, 200));

    // Small changes, one after the other: each of the buffers has to have all of them.
    let mut viewer = viewer;
    for step in 0..12u32 {
        let (x, y) = (step * 23 % 300, step * 41 % 200);
        pixels[((y * 300 + x) * 4) as usize] ^= 0xff;
        let pixel = Rect {
            x,
            y,
            width: 1,
            height: 1,
        };
        console.display.show(300, 200, pixels.clone(), vec![pixel]);
        let expected = pixels.clone();
        let (next, seen) = with(viewer, move |viewer| viewer.until(&expected)).await;
        let [area] = seen.damage[..] else {
            panic!("{:?}", seen.damage);
        };
        assert_eq!((area.x, area.y), (x / 64 * 64, y / 64 * 64));
        viewer = next;
    }

    // Another size, and the text of vmlab-hv while the guest shows nothing.
    let larger = pattern(500, 130);
    console
        .display
        .show(500, 130, larger.clone(), whole(500, 130));
    let (viewer, seen) = with(viewer, move |viewer| viewer.until(&larger)).await;
    assert_eq!(seen.size, (500, 130));
    assert_eq!(seen.damage, whole(500, 130));
    assert!(!seen.flags.has(FrameFlags::PLACEHOLDER));
    console.display.placeholder();
    let empty = [42, 42, 42, 0].repeat(500 * 130);
    let (_, seen) = with(viewer, move |viewer| viewer.until(&empty)).await;
    assert!(seen.flags.has(FrameFlags::PLACEHOLDER));
}

#[tokio::test(flavor = "multi_thread")]
async fn v2_a_viewer_that_is_behind_gets_the_newest_picture_and_no_queue() {
    let console = Console::new(640, 480);
    let viewer = console.viewer().await;
    let paint = |step: u8| [step, 1, 2, 0].repeat(640 * 480);
    let first = pattern(640, 480);
    let (viewer, _) = with(viewer, move |viewer| viewer.until(&first)).await;
    // It takes the next two and lets go of none.
    console.display.show(640, 480, paint(1), whole(640, 480));
    let (viewer, one) = with(viewer, Viewer::picture).await;
    console.display.show(640, 480, paint(2), whole(640, 480));
    let (viewer, two) = with(viewer, Viewer::picture).await;
    let held = [one, two];
    assert_eq!([held[0].pixels[0], held[1].pixels[0]], [1, 2]);
    // Many more come, and none of them is sent.
    for step in 3..60 {
        console.display.show(640, 480, paint(step), whole(640, 480));
        sleep(Duration::from_millis(2)).await;
    }
    assert!(has_nothing(viewer.client.stream()), "a third picture came");
    // The next one is the last that the machine has made.
    let (viewer, next) = with(viewer, move |viewer| {
        viewer.release(&held[0]);
        viewer.picture()
    })
    .await;
    assert_eq!(next.pixels, paint(59));
    // The first two buffers still have what they had.
    let (_, ()) = with(viewer, move |viewer| {
        let surface = viewer.surface.as_ref().unwrap();
        let second = read(surface, next.buffer, (0, 0), (1, 1));
        assert_eq!(second[0], 59);
    })
    .await;
}

/// No byte of the helper waits for the viewer.
fn has_nothing(stream: &StdStream) -> bool {
    let flags = rustix::net::RecvFlags::PEEK | rustix::net::RecvFlags::DONTWAIT;
    let read = rustix::net::recv(stream, &mut [0][..], flags);
    read.is_err_and(|error| error == rustix::io::Errno::AGAIN)
}

#[tokio::test(flavor = "multi_thread")]
async fn v5_input_and_cursor_do_not_wait_for_a_picture() {
    let console = Console::new(64, 64);
    let mut viewer = console.viewer().await;
    let cursor = Cursor {
        width: 64,
        height: 64,
        hot_x: 3,
        hot_y: 4,
        argb: (0..64 * 64 * 4).map(|n| (n % 251) as u8).collect(),
        x: 7,
        y: 8,
        visible: true,
    };
    console.display.cursor(cursor.clone());
    // No picture is released here, so none can come after the second one.
    let found = with(viewer, move |viewer| {
        let mut shape = false;
        loop {
            match viewer.next() {
                Err(Message::CursorShape { argb, hot_x, .. }) => {
                    shape = (argb, hot_x) == (cursor.argb.clone(), 3);
                }
                Err(Message::CursorState {
                    x: 7,
                    y: 8,
                    visible: true,
                }) if shape => return,
                _ => {}
            }
        }
    });
    viewer = found.await.0;
    let sent = [
        Message::PointerAbs {
            x: 1,
            y: 2,
            width: 64,
            height: 64,
        },
        Message::Buttons { mask: 1 },
        Message::Scroll { dx: 0, dy: -1 },
        Message::Key {
            qcode: "a".into(),
            down: true,
        },
        // The guest follows the size of the window.
        Message::RequestSize {
            width: 1280,
            height: 720,
        },
    ];
    for message in &sent {
        viewer.client.send(message).unwrap();
    }
    let inputs = console.display.inputs.clone();
    let came = async |count| {
        let wait = async {
            while inputs.lock().unwrap().len() < count {
                sleep(Duration::from_millis(5)).await;
            }
        };
        timeout(Duration::from_secs(20), wait).await.unwrap();
        inputs.lock().unwrap().clone()
    };
    assert_eq!(came(5).await, sent);
    // The window closes with a key and a button down, and the guest is told.
    drop(viewer);
    let after = came(6).await;
    let up = Message::Key {
        qcode: "a".into(),
        down: false,
    };
    assert!(after[4..].contains(&up), "{after:?}");
    assert!(
        after[4..].contains(&Message::Buttons { mask: 0 }),
        "{after:?}"
    );
}

/// Noise does not pack, and the largest cursor is longer than a message may be.
#[tokio::test(flavor = "multi_thread")]
async fn a_cursor_that_does_not_fit_leaves_the_console_open() {
    let console = Console::new(64, 64);
    let viewer = console.viewer().await;
    let mut state = 1u32;
    let noise = std::iter::repeat_with(|| {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 24) as u8
    });
    let cursor = |side: u32, argb: Vec<u8>, x| Cursor {
        width: side,
        height: side,
        hot_x: 0,
        hot_y: 0,
        argb,
        x,
        y: 0,
        visible: true,
    };
    let large = cursor(1024, noise.take(1024 * 1024 * 4).collect(), 5);
    console.display.cursor(large);
    // Where it is still comes, and then the next shape on the same connection.
    let is_at = |wanted| move |message: &Message| matches!(message, Message::CursorState { x, .. } if *x == wanted);
    let until = async |viewer, is_it: Box<dyn Fn(&Message) -> bool + Send>| {
        with(viewer, move |viewer| {
            loop {
                match viewer.next() {
                    Err(message) if is_it(&message) => return,
                    Err(Message::CursorShape { width: 1024, .. }) => panic!("it was sent"),
                    _ => {}
                }
            }
        })
        .await
        .0
    };
    let viewer = until(viewer, Box::new(is_at(5))).await;
    console.display.cursor(cursor(8, vec![9; 8 * 8 * 4], 6));
    let is_small = |message: &Message| matches!(message, Message::CursorShape { width: 8, .. });
    let viewer = until(viewer, Box::new(is_small)).await;
    until(viewer, Box::new(is_at(6))).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn after_a_cut_the_viewer_gets_the_picture_again() {
    let console = Console::new(200, 100);
    let viewer = console.viewer().await;
    let first = pattern(200, 100);
    let (viewer, _) = with(viewer, move |viewer| viewer.until(&first)).await;
    console.is_there.store(false, Ordering::SeqCst);
    console.display.vanish();
    // The viewer sees the end, and tries again.
    let ended = with(viewer, |viewer| while viewer.client.receive().is_ok() {});
    drop(ended.await);
    console.display.reappear();
    let pixels = vec![9; 200 * 100 * 4];
    console
        .display
        .show(200, 100, pixels.clone(), whole(200, 100));
    sleep(Duration::from_millis(600)).await;
    console.is_there.store(true, Ordering::SeqCst);
    let viewer = console.viewer().await;
    with(viewer, move |viewer| viewer.until(&pixels)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_that_breaks_a_rule_loses_the_picture() {
    let display = fake::spawn(64, 64);
    let shown = |number| FromClient::Shown(number).encode();
    let start = FromClient::Start { codecs: u32::MAX }.encode();
    for (messages, is_good) in [
        (vec![start.clone(), shown(1)], true),
        (vec![start.clone(), shown(9)], false),
        (vec![start.clone(), start.clone()], false),
        (vec![start.clone(), vec![77]], false),
        (vec![shown(1)], false),
    ] {
        let want = Want::Picture("web/a".into());
        let mut picture = channel(display.path.clone(), want).await.unwrap();
        let (first, rest) = messages.split_first().unwrap();
        send_message(&mut picture, first).await.unwrap();
        let read = vmlab_link::conn::read_message(&mut picture);
        let answer = timeout(Duration::from_secs(20), read).await.unwrap();
        if *first == start {
            let answer = answer.unwrap().unwrap();
            let start = FromServer::Start { codecs: CODECS };
            assert_eq!(FromServer::decode(&answer).unwrap(), start);
        } else {
            assert!(!matches!(answer, Ok(Some(_))));
            continue;
        }
        for message in rest {
            send_message(&mut picture, message).await.unwrap();
        }
        let end =
            async { while let Ok(Some(_)) = vmlab_link::conn::read_message(&mut picture).await {} };
        let ended = timeout(Duration::from_millis(500), end).await.is_ok();
        assert_eq!(!ended, is_good, "{messages:?}");
        let _ = picture.shutdown().await;
    }
}
