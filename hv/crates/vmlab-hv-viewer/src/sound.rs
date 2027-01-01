//! The sound of a machine that runs on a server, and the microphone of this
//! computer for it.
//!
//! vmlab-hv plays the sound of a machine itself, on the computer that it runs
//! on. For a machine on a server that is the wrong one, so vmlab gives this
//! viewer a socket to take the sound from (`--sound`), and the window plays
//! it. Sound and microphone have a connection each, and none of them waits
//! for the picture.
//!
//! The microphone is off until the user turns it on in the menu of the
//! window. Before that no connection for it is there, and the sound server
//! is not asked for it. While it is on, this computer records only as long as
//! the guest does.

use std::io;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use vmlab_hv_audio::line::{Frame, Line, decode, encode};
use vmlab_hv_audio::{AudioFormat, CaptureSource, DEEP_FRAMES, HostAudio, PlaybackSink, SampleFormat};
use vmlab_hv_display::{Capabilities, Capture, Client, Message, SoundEncoding};

/// The pauses between two tries to connect: doubled up to the last one.
const FIRST_PAUSE: Duration = Duration::from_millis(250);
const LAST_PAUSE: Duration = Duration::from_secs(5);
/// The pause when the machine has no sound, or this computer has no sound
/// server.
const LONG_PAUSE: Duration = Duration::from_secs(30);
/// How often the queue of the sound server is filled, and the microphone is
/// read.
const TICK: Duration = Duration::from_millis(2);
/// The stream of the sound server stays so long after the last sound.
const IDLE: Duration = Duration::from_secs(10);
/// What goes to the sound server at once, in frames.
const PART: usize = 64;
/// What waits there when it does not say what it wants, in frames: the first value, and
/// what comes to it each time that all of it was taken. A busy computer needs more.
const QUEUE: usize = 512;
const DEEPER: usize = 256;
/// Pieces of sound that wait for the thread which plays them.
const PIECES: usize = 1024;

/// Opens the sound server of this computer.
type Select = dyn Fn() -> Arc<dyn HostAudio> + Send + Sync;

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the window says about the microphone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Microphone {
    /// The guest has none.
    #[default]
    None,
    Off,
    /// The user has turned it on, and the guest cannot hear it now.
    Waits,
    On,
    /// The guest records.
    Heard,
}

impl Microphone {
    /// Whether the user has turned it on. `None` when there is none.
    pub fn is_on(self) -> Option<bool> {
        (self != Self::None).then_some(self != Self::Off)
    }

    /// The beginning of the title, where a narrow window shows it too.
    pub fn title(self) -> &'static str {
        match self {
            Self::None | Self::Off => "",
            Self::Waits => "[microphone on, not connected] ",
            Self::On => "[microphone on] ",
            Self::Heard => "[microphone on, guest records] ",
        }
    }
}

#[derive(Default)]
struct State {
    /// The machine has a microphone.
    is_there: bool,
    /// The user has turned it on.
    is_wanted: bool,
    is_connected: bool,
    is_heard: bool,
    /// The connection, to end it at once.
    connection: Option<UnixStream>,
    is_over: bool,
}

struct Shared {
    path: PathBuf,
    select: Box<Select>,
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    /// Waits, and says whether the window is still open.
    fn sleep(&self, time: Duration) -> bool {
        let wait = self
            .changed
            .wait_timeout_while(lock(&self.state), time, |state| !state.is_over);
        !wait.unwrap_or_else(PoisonError::into_inner).0.is_over
    }
}

/// The sound of one window. It ends with this value.
pub struct Sound {
    shared: Arc<Shared>,
}

impl Sound {
    /// Plays what the machine at this display socket plays.
    pub fn start(path: &Path, machine: &str) -> io::Result<Self> {
        let name = format!("vmlab.{machine}");
        let description = format!("vmlab {machine}");
        Self::start_with(
            path,
            Box::new(move || vmlab_hv_audio::select_backend(&name, &description)),
        )
    }

    fn start_with(path: &Path, select: Box<Select>) -> io::Result<Self> {
        let shared = Arc::new(Shared {
            path: path.to_owned(),
            select,
            state: Mutex::default(),
            changed: Condvar::new(),
        });
        let sound = Self {
            shared: shared.clone(),
        };
        let of_speaker = shared.clone();
        thread::Builder::new()
            .name("viewer-sound".into())
            .spawn(move || play_all(&of_speaker))?;
        thread::Builder::new()
            .name("viewer-microphone".into())
            .spawn(move || record_all(&shared))?;
        Ok(sound)
    }

    /// The user turns the microphone on or off.
    pub fn set_microphone(&self, on: bool) {
        let mut state = lock(&self.shared.state);
        state.is_wanted = on;
        if !on {
            hang_up(&mut state);
        }
        self.shared.changed.notify_all();
    }

    pub fn microphone(&self) -> Microphone {
        let state = lock(&self.shared.state);
        match *state {
            State {
                is_wanted: false,
                is_there: false,
                ..
            } => Microphone::None,
            State {
                is_wanted: false, ..
            } => Microphone::Off,
            State {
                is_connected: false,
                ..
            } => Microphone::Waits,
            State { is_heard: true, .. } => Microphone::Heard,
            _ => Microphone::On,
        }
    }
}

impl Drop for Sound {
    fn drop(&mut self) {
        let mut state = lock(&self.shared.state);
        state.is_over = true;
        state.is_wanted = false;
        hang_up(&mut state);
        self.shared.changed.notify_all();
    }
}

fn hang_up(state: &mut State) {
    (state.is_connected, state.is_heard) = (false, false);
    if let Some(connection) = state.connection.take() {
        let _ = connection.shutdown(Shutdown::Both);
    }
}

fn connect(shared: &Shared, capabilities: u32) -> io::Result<Client> {
    Client::connect(&shared.path, Capabilities(capabilities))
}

// ---- The sound of the machine --------------------------------------------

fn play_all(shared: &Shared) {
    let mut speaker = Speaker {
        select: &*shared.select,
        out: None,
        silent_until: None,
    };
    let mut pause = FIRST_PAUSE;
    loop {
        let wait = match connect(shared, Capabilities::AUDIO | Capabilities::MICROPHONE) {
            Ok(client) => {
                let has = |bit| client.capabilities.has(bit);
                lock(&shared.state).is_there = has(Capabilities::MICROPHONE);
                match has(Capabilities::AUDIO) {
                    true => {
                        pause = FIRST_PAUSE;
                        play(shared, client, &mut speaker);
                        pause
                    }
                    false => LONG_PAUSE,
                }
            }
            Err(_) => {
                pause = (pause * 2).min(LAST_PAUSE);
                pause
            }
        };
        if !shared.sleep(wait) {
            return;
        }
    }
}

/// Plays one connection until it ends.
fn play(shared: &Shared, client: Client, speaker: &mut Speaker) {
    let Ok(stream) = client.stream().try_clone() else {
        return;
    };
    let (sender, pieces) = mpsc::sync_channel(PIECES);
    let reader = thread::Builder::new()
        .name("viewer-sound-in".into())
        .spawn(move || {
            while let Ok(packet) = client.receive() {
                // A thread that waits for the sound server loses pieces, and
                // the connection is not held up.
                if let Err(mpsc::TrySendError::Disconnected(_)) = sender.try_send(packet.message) {
                    return;
                }
            }
        });
    if reader.is_ok() {
        while !lock(&shared.state).is_over && speaker.go_on(&pieces) {}
    }
    let _ = stream.shutdown(Shutdown::Both);
}

/// The sound server of this computer, and the stream there.
struct Speaker<'a> {
    select: &'a Select,
    out: Option<Out>,
    /// There is no sound server. The next look is then.
    silent_until: Option<Instant>,
}

struct Out {
    format: AudioFormat,
    sink: Box<dyn PlaybackSink>,
    line: Line,
    /// What waits in the sound server now, in frames.
    queue: usize,
    /// When the line has last played something.
    used: Instant,
    frames: Vec<Frame>,
    pcm: Vec<u8>,
}

impl Speaker<'_> {
    /// Takes what has come and fills the queue of the sound server. `false`
    /// when the connection is over.
    fn go_on(&mut self, pieces: &Receiver<Message>) -> bool {
        // Nothing has to be done while nothing plays. The window can close,
        // so this does not wait for ever.
        let wait = match self.out {
            Some(_) => TICK,
            None => Duration::from_millis(200),
        };
        match pieces.recv_timeout(wait) {
            Ok(piece) => self.take(piece),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return false,
        }
        loop {
            match pieces.try_recv() {
                Ok(piece) => self.take(piece),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return false,
            }
        }
        let is_done = self
            .out
            .as_mut()
            .is_some_and(|out| !out.fill() || out.used.elapsed() > IDLE);
        if is_done {
            self.out = None;
        }
        true
    }

    fn take(&mut self, piece: Message) {
        let Message::Sound {
            time_ns,
            rate,
            channels,
            encoding,
            pcm,
            ..
        } = piece
        else {
            return;
        };
        let from = format(encoding, channels, rate);
        let to = AudioFormat {
            channels: 2,
            ..from
        };
        if self.out.as_ref().is_none_or(|out| out.format != to) {
            self.out = None;
            self.out = self.open(to);
        }
        if let Some(out) = &mut self.out {
            out.frames.clear();
            decode(from, &pcm, &mut out.frames);
            out.line.push(time_ns, &out.frames);
        }
    }

    fn open(&mut self, format: AudioFormat) -> Option<Out> {
        if self
            .silent_until
            .is_some_and(|until| Instant::now() < until)
        {
            return None;
        }
        let host = (self.select)();
        let sink = match host.name() {
            "null" => Err("no sound server of this computer can be reached".to_owned()),
            _ => host
                .open_deep(format)
                .map_err(|error| error.to_string()),
        };
        match sink {
            Ok(sink) => {
                self.silent_until = None;
                Some(Out {
                    format,
                    sink,
                    line: Line::new(format.rate),
                    queue: QUEUE,
                    used: Instant::now(),
                    frames: Vec::new(),
                    pcm: vec![0; PART * format.frame_bytes()],
                })
            }
            Err(error) => {
                if self.silent_until.is_none() {
                    eprintln!("this window plays no sound: {error}");
                }
                self.silent_until = Some(Instant::now() + LONG_PAUSE);
                None
            }
        }
    }
}

impl Out {
    /// Fills the queue of the sound server. `false` when it has gone.
    fn fill(&mut self) -> bool {
        let size = self.format.frame_bytes();
        let limit = self.sink.queue_limit_bytes().unwrap_or_else(|| {
            if self.line.is_playing() && self.sink.queued_bytes() == 0 {
                self.queue = (self.queue + DEEPER).min(DEEP_FRAMES);
            }
            self.queue * size
        });
        // It does not ask for more than fits, whatever it says.
        for _ in 0..=limit / self.pcm.len() {
            let Some(room) = self.sink.room_bytes() else {
                return false;
            };
            if room < self.pcm.len() || self.sink.queued_bytes() + self.pcm.len() > limit {
                break;
            }
            self.frames.clear();
            self.frames.resize(PART, [0.0; 2]);
            self.line.pull(&mut self.frames);
            encode(self.format, &self.frames, &mut self.pcm);
            self.sink.write_period(&self.pcm);
            if self.line.is_playing() {
                self.used = Instant::now();
            }
        }
        true
    }
}

fn format(encoding: SoundEncoding, channels: u32, rate: u32) -> AudioFormat {
    AudioFormat {
        sample_format: match encoding {
            SoundEncoding::S16Le => SampleFormat::S16Le,
            SoundEncoding::F32Le => SampleFormat::F32Le,
        },
        // The protocol allows one or two.
        channels: channels as u8,
        rate,
    }
}

// ---- The microphone ------------------------------------------------------

fn record_all(shared: &Shared) {
    loop {
        {
            let waits = |state: &mut State| !state.is_over && !state.is_wanted;
            let state = shared
                .changed
                .wait_while(lock(&shared.state), waits)
                .unwrap_or_else(PoisonError::into_inner);
            if state.is_over {
                return;
            }
        }
        if let Ok(client) = connect(shared, Capabilities::MICROPHONE)
            && client.capabilities.has(Capabilities::MICROPHONE)
            && let Ok(stream) = client.stream().try_clone()
        {
            let is_wanted = {
                let mut state = lock(&shared.state);
                if state.is_wanted {
                    state.connection = Some(stream);
                    state.is_connected = true;
                }
                state.is_wanted
            };
            if is_wanted {
                record(shared, Arc::new(client));
                hang_up(&mut lock(&shared.state));
            }
        }
        // Turned off and on again in this time, it waits a moment.
        if !shared.sleep(FIRST_PAUSE * 2) {
            return;
        }
    }
}

/// Gives the machine what this computer records, while it wants it.
fn record(shared: &Shared, client: Arc<Client>) {
    let wanted = Arc::new(Mutex::new(None::<Capture>));
    let is_over = Arc::new(AtomicBool::new(false));
    let (reading, telling, ending) = (client.clone(), wanted.clone(), is_over.clone());
    let reader = thread::Builder::new()
        .name("viewer-microphone-in".into())
        .spawn(move || {
            while let Ok(packet) = reading.receive() {
                if let Message::Capture(capture) = packet.message {
                    *lock(&telling) = capture;
                }
            }
            ending.store(true, Ordering::Release);
        });
    if reader.is_err() {
        return;
    }
    let mut source: Option<(Capture, Option<Box<dyn CaptureSource>>)> = None;
    let mut pcm = Vec::new();
    let mut frames = 0u64;
    while !is_over.load(Ordering::Acquire) {
        let wanted = *lock(&wanted);
        if wanted != source.as_ref().map(|(capture, _)| *capture) {
            // The old one has to go first.
            source.take();
            source = wanted.map(|capture| (capture, open_source(shared, capture)));
            lock(&shared.state).is_heard = source.as_ref().is_some_and(|(_, s)| s.is_some());
        }
        if let Some((capture, Some(source))) = &mut source {
            pcm.resize(source.latency_bytes(), 0);
            if !pcm.is_empty() {
                source.read_period(&mut pcm);
                let size = format(capture.encoding, capture.channels, capture.rate).frame_bytes();
                let message = Message::Sound {
                    time_ns: (u128::from(frames) * 1_000_000_000 / u128::from(capture.rate)) as u64,
                    stream: capture.stream,
                    rate: capture.rate,
                    channels: capture.channels,
                    encoding: capture.encoding,
                    pcm: pcm.clone(),
                };
                frames += (pcm.len() / size) as u64;
                if client.send(&message).is_err() {
                    return;
                }
            }
        }
        thread::sleep(TICK);
    }
}

fn open_source(shared: &Shared, capture: Capture) -> Option<Box<dyn CaptureSource>> {
    let host = (shared.select)();
    let source = match host.name() {
        "null" => Err("no sound server of this computer can be reached".to_owned()),
        _ => host
            .open_capture(format(capture.encoding, capture.channels, capture.rate))
            .map_err(|error| error.to_string()),
    };
    source
        .inspect_err(|error| eprintln!("the guest does not hear the microphone: {error}"))
        .ok()
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::AtomicUsize;

    use vmlab_hv_audio::AudioError;
    use vmlab_hv_display::protocol::VERSION;
    use vmlab_hv_display::{receive, send};

    use super::*;

    /// A sound server whose speaker takes what is there, and whose microphone
    /// always gives the same sample.
    #[derive(Clone, Default)]
    struct Host {
        played: Arc<Mutex<Vec<u8>>>,
        recording: Arc<AtomicUsize>,
    }
    struct Stream(Host);

    impl HostAudio for Host {
        fn name(&self) -> &'static str {
            "test"
        }
        fn open_playback(&self, _: AudioFormat) -> Result<Box<dyn PlaybackSink>, AudioError> {
            Ok(Box::new(Stream(self.clone())))
        }
        fn open_capture(&self, _: AudioFormat) -> Result<Box<dyn CaptureSource>, AudioError> {
            self.recording.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(Source(self.clone())))
        }
    }
    impl PlaybackSink for Stream {
        fn write_period(&mut self, pcm: &[u8]) {
            lock(&self.0.played).extend(pcm);
        }
        fn latency_bytes(&self) -> usize {
            0
        }
        fn queue_limit_bytes(&self) -> Option<usize> {
            Some(PART * 4)
        }
        fn room_bytes(&self) -> Option<usize> {
            Some(1 << 20)
        }
    }
    struct Source(Host);
    impl CaptureSource for Source {
        fn read_period(&mut self, out: &mut [u8]) {
            out.fill(3);
        }
        fn latency_bytes(&self) -> usize {
            96
        }
    }
    impl Drop for Source {
        fn drop(&mut self) {
            self.0.recording.fetch_sub(1, Ordering::SeqCst);
        }
    }

    fn until(what: &str, mut is_so: impl FnMut() -> bool) {
        let start = Instant::now();
        while !is_so() {
            assert!(start.elapsed() < Duration::from_secs(20), "{what}");
            thread::sleep(Duration::from_millis(2));
        }
    }

    /// The next connection, which asks for these capabilities and gets those.
    fn accept(listener: &UnixListener, asked: u32, given: u32) -> UnixStream {
        let stream = listener.accept().unwrap().0;
        let hello = |capabilities| Message::Hello {
            version: VERSION,
            capabilities: Capabilities(capabilities),
        };
        assert_eq!(receive(&stream).unwrap().message, hello(asked));
        send(&stream, &hello(given), &[]).unwrap();
        stream
    }

    fn sound(pcm: Vec<u8>) -> Message {
        Message::Sound {
            time_ns: 0,
            stream: 1,
            rate: 48_000,
            channels: 1,
            encoding: SoundEncoding::S16Le,
            pcm,
        }
    }

    const BOTH: u32 = Capabilities::AUDIO | Capabilities::MICROPHONE;

    fn start() -> (tempfile::TempDir, UnixListener, Host, Sound) {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("sound.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let host = Host::default();
        let select = host.clone();
        let sound = Sound::start_with(&path, Box::new(move || Arc::new(select.clone()))).unwrap();
        (folder, listener, host, sound)
    }

    #[test]
    fn the_sound_of_the_guest_is_played_also_after_a_loss() {
        let (_folder, listener, host, window) = start();
        for _ in 0..2 {
            let stream = accept(&listener, BOTH, Capabilities::AUDIO);
            lock(&host.played).clear();
            send(&stream, &sound(1000i16.to_le_bytes().repeat(4800)), &[]).unwrap();
            until("the sound", || {
                let played = lock(&host.played);
                let loud = played.as_chunks::<2>().0.iter();
                loud.filter(|sample| i16::from_le_bytes(**sample) == 1000)
                    .count()
                    > 2 * 4000
            });
            assert_eq!(window.microphone(), Microphone::None);
        }
    }

    #[test]
    fn a_queue_that_was_emptied_gets_deeper() {
        /// It says nothing about its queue.
        struct Sink(Arc<AtomicUsize>);
        impl PlaybackSink for Sink {
            fn write_period(&mut self, pcm: &[u8]) {
                self.0.fetch_add(pcm.len(), Ordering::SeqCst);
            }
            fn latency_bytes(&self) -> usize {
                0
            }
            fn queued_bytes(&self) -> usize {
                self.0.load(Ordering::SeqCst)
            }
            fn room_bytes(&self) -> Option<usize> {
                Some(1 << 20)
            }
        }
        let format = format(SoundEncoding::S16Le, 2, 48_000);
        let queued = Arc::new(AtomicUsize::new(0));
        let mut out = Out {
            format,
            sink: Box::new(Sink(queued.clone())),
            line: Line::new(format.rate),
            queue: QUEUE,
            used: Instant::now(),
            frames: Vec::new(),
            pcm: vec![0; PART * format.frame_bytes()],
        };
        // More than is taken, because the line cuts what it has too much of.
        out.line.push(0, &[[0.5; 2]; 4 * DEEP_FRAMES]);
        assert!(out.fill());
        let frames = || queued.load(Ordering::SeqCst) / 4;
        assert_eq!(frames(), QUEUE);
        // The sound server takes a part as it should, and then more than there is.
        queued.fetch_sub(256 * 4, Ordering::SeqCst);
        assert!(out.fill());
        assert_eq!(frames(), QUEUE);
        // Between two of them the line can stop for a moment, and no queue grows then.
        let mut depth = QUEUE;
        for _ in 0..50 {
            queued.store(0, Ordering::SeqCst);
            out.line.push(0, &[[0.5; 2]; 2 * DEEP_FRAMES]);
            assert!(out.fill());
            assert!(frames() == depth || frames() == (depth + DEEPER).min(DEEP_FRAMES));
            depth = frames();
        }
        assert_eq!(depth, DEEP_FRAMES);
    }

    #[test]
    fn the_microphone_is_heard_only_while_the_user_and_the_guest_want_it() {
        let (_folder, listener, host, window) = start();
        let _sound = accept(&listener, BOTH, BOTH);
        until("the microphone of the machine", || {
            window.microphone() == Microphone::Off
        });
        listener.set_nonblocking(true).unwrap();
        thread::sleep(Duration::from_millis(100));
        assert!(listener.accept().is_err(), "a connection without consent");
        listener.set_nonblocking(false).unwrap();

        window.set_microphone(true);
        let only = Capabilities::MICROPHONE;
        let stream = accept(&listener, only, only);
        until("the consent", || window.microphone() == Microphone::On);
        assert_eq!(host.recording.load(Ordering::SeqCst), 0);
        let capture = Capture {
            stream: 5,
            rate: 48_000,
            channels: 2,
            encoding: SoundEncoding::S16Le,
        };
        send(&stream, &Message::Capture(Some(capture)), &[]).unwrap();
        let Message::Sound { stream: 5, pcm, .. } = receive(&stream).unwrap().message else {
            panic!("no sound of the microphone");
        };
        assert_eq!(pcm, [3; 96]);
        until("the title", || window.microphone() == Microphone::Heard);
        send(&stream, &Message::Capture(None), &[]).unwrap();
        until("the end of the record", || {
            host.recording.load(Ordering::SeqCst) == 0
        });
        send(&stream, &Message::Capture(Some(capture)), &[]).unwrap();
        until("the record again", || {
            host.recording.load(Ordering::SeqCst) == 1
        });

        // The guest still wants it, and the user does not.
        window.set_microphone(false);
        assert_eq!(window.microphone(), Microphone::Off);
        until("the end of the connection", || receive(&stream).is_err());
        until("the end of the last record", || {
            host.recording.load(Ordering::SeqCst) == 0
        });
    }

    #[test]
    fn a_microphone_that_another_window_has_waits() {
        let (_folder, listener, host, window) = start();
        let _sound = accept(&listener, BOTH, BOTH);
        window.set_microphone(true);
        for _ in 0..2 {
            accept(&listener, Capabilities::MICROPHONE, 0);
            assert_eq!(window.microphone(), Microphone::Waits);
        }
        assert_eq!(host.recording.load(Ordering::SeqCst), 0);
        assert!(!Microphone::Waits.title().is_empty());
    }
}
