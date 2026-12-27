//! The USB sound device into a private PipeWire whose clock is wrong (card
//! #3489). The packets come by the clock of the host, and the PipeWire
//! server alone runs with `support/skewed_clock.c`, so its null sink plays
//! at another rate. The recording of that sink is judged by
//! `hv/scripts/tone-breaks.py`. Nothing reaches a sound card.
//!
//! Ignored: it takes as long as the sound that it plays. Run it with
//! `cargo test --release -p vmlab-hv-tests --features pipewire --test
//! audio_clocks -- --ignored --nocapture`. `VMLAB_CLOCK_PPM` (100) is how
//! much faster the sink is, `VMLAB_CLOCK_SECONDS` (600) the length of the
//! tone, `VMLAB_CLOCK_KEEP` a folder for the recordings and the fill, and
//! `VMLAB_CLOCK_FOLLOW=0` plays without the correction, as the HDA does.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use vmlab_hv_devices::DeviceError;
use vmlab_hv_devices::audio::pipewire::PipeWireHost;
use vmlab_hv_devices::audio::{AudioFormat, CaptureSource, HostAudio, PlaybackSink};
use vmlab_hv_devices::usb::{SetupPacket, UsbAudio, UsbDevice, UsbTransfer};

#[path = "support/audio_pipewire.rs"]
mod audio_pipewire;
use audio_pipewire::SilentPipeWire;

const RATE: u64 = 48_000;
const PACKET: u64 = 48;
const TONES: [f64; 2] = [440.0, 443.0];

fn setting<T: std::str::FromStr>(name: &str, default: T) -> T {
    match std::env::var(name) {
        Ok(text) => text.parse().ok().unwrap_or_else(|| panic!("{name}={text}")),
        Err(_) => default,
    }
}

/// The lines in which the backend says what each callback got.
struct Pulls(Mutex<String>);

impl log::Log for Pulls {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.target().ends_with("pipewire::pull") || metadata.level() <= log::Level::Warn
    }
    fn log(&self, record: &log::Record) {
        static BEGAN: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        if self.enabled(record.metadata()) {
            let at = BEGAN.get_or_init(Instant::now).elapsed().as_secs_f64();
            let mut text = self.0.lock().unwrap();
            writeln!(text, "{at:.4} {}", record.args()).unwrap();
        }
    }
    fn flush(&self) {}
}

static PULLS: Pulls = Pulls(Mutex::new(String::new()));

/// A sink that hides the wish of the device to follow the packets.
struct Plain(PipeWireHost);
struct PlainSink(Box<dyn PlaybackSink>);

impl HostAudio for Plain {
    fn name(&self) -> &'static str {
        "plain"
    }
    fn open_playback(&self, format: AudioFormat) -> Result<Box<dyn PlaybackSink>, DeviceError> {
        Ok(Box::new(PlainSink(self.0.open_playback(format)?)))
    }
    fn open_capture(&self, format: AudioFormat) -> Result<Box<dyn CaptureSource>, DeviceError> {
        self.0.open_capture(format)
    }
}

impl PlaybackSink for PlainSink {
    fn write_period(&mut self, pcm: &[u8]) {
        self.0.write_period(pcm);
    }
    fn latency_bytes(&self) -> usize {
        self.0.latency_bytes()
    }
    fn queued_bytes(&self) -> usize {
        self.0.queued_bytes()
    }
}

fn set_interface(device: &mut UsbAudio, setting: u8) {
    let request = SetupPacket::from_bytes([1, 11, setting, 0, 1, 0, 0, 0]);
    while device.control(request, &[]) == UsbTransfer::Nak {
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// `seconds` of the tone, one packet each millisecond of the host's clock.
fn play(device: &mut UsbAudio, seconds: u64) {
    set_interface(device, 1);
    let began = Instant::now();
    for n in 0..seconds * RATE / PACKET {
        let mut packet = [0; PACKET as usize * 4];
        for (i, frame) in packet.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            // The frequencies are whole, so the phase repeats each second.
            let at = ((n * PACKET + i as u64) % RATE) as f64 / RATE as f64;
            for (channel, tone) in TONES.iter().enumerate() {
                let sample = (std::f64::consts::TAU * tone * at).sin() * 8000.0;
                frame[channel * 2..][..2].copy_from_slice(&(sample.round() as i16).to_le_bytes());
            }
        }
        std::thread::sleep(
            (began + Duration::from_millis(n)).saturating_duration_since(Instant::now()),
        );
        let sent = device.transfer(1, &packet, packet.len());
        assert_eq!(sent, UsbTransfer::Out(packet.len()));
    }
    set_interface(device, 0);
}

fn run(program: &str, directory: &Path, args: &[&str]) -> String {
    let output = audio_pipewire::command(program, directory)
        .args(args)
        .stdout(Stdio::piped())
        .output()
        .unwrap();
    assert!(output.status.success(), "{program} {args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

/// Take the null sink away from the server, and give it a new one after
/// `time`. The stream of the device has no sink in between.
fn sink_goes_away(directory: &Path, time: Duration) {
    let objects: Vec<serde_json::Value> =
        serde_json::from_str(&run("pw-dump", directory, &[])).unwrap();
    let sink = objects
        .iter()
        .find(|o| o["info"]["props"]["node.name"] == "quality-null")
        .expect("the null sink");
    run(
        "pw-cli",
        directory,
        &["destroy", &sink["id"].as_u64().unwrap().to_string()],
    );
    std::thread::sleep(time);
    run(
        "pw-cli",
        directory,
        &[
            "create-node",
            "adapter",
            "{ factory.name = support.null-audio-sink node.name = quality-null \
               media.class = Audio/Sink audio.position = [ FL FR ] node.driver = true \
               object.linger = true \
               adapter.auto-port-config = { mode = dsp monitor = true control = false } }",
        ],
    );
}

/// Record the null sink for `time`.
fn record(directory: &Path, file: &Path, time: Duration) {
    let mut recorder = audio_pipewire::command("pw-record", directory)
        .args(["--target", "quality-null", "--rate", "48000"])
        .args(["--channels", "2", "--format", "s16", "--latency", "256"])
        .args(["--raw", "--properties", "stream.capture.sink=true"])
        .arg(file)
        .spawn()
        .unwrap();
    std::thread::sleep(time);
    // SAFETY: this PID is our live child, and SIGINT flushes its output.
    assert_eq!(unsafe { libc::kill(recorder.id() as i32, libc::SIGINT) }, 0);
    recorder.wait().unwrap();
}

/// The first line that the tool says of the recording, and whether the tone
/// is without a break after its first `skip` seconds.
fn judge(recording: &Path, skip: f64) -> (String, bool) {
    let tool = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/tone-breaks.py");
    let output = Command::new("uv")
        .args(["run", "-q", "--no-project", "--with", "numpy==2.3.5"])
        .arg("python")
        .arg(tool)
        .arg(recording)
        .args(["--from", &skip.to_string()])
        .output()
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(
        text.starts_with("tone "),
        "{text}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let shown: Vec<&str> = text.lines().take(12).collect();
    (shown.join("\n"), output.status.success())
}

#[test]
#[ignore = "plays for ten minutes; needs PipeWire, WirePlumber, pw-record, cc and uv"]
fn a_tone_stays_whole_on_a_sink_with_another_clock() {
    let ppm: f64 = setting("VMLAB_CLOCK_PPM", 100.0);
    let seconds: u64 = setting("VMLAB_CLOCK_SECONDS", 600);
    let follow = setting("VMLAB_CLOCK_FOLLOW", 1u8) != 0;
    let directory = tempfile::tempdir_in("/tmp").unwrap();
    let path = directory.path();
    let library = path.join("skewed_clock.so");
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/skewed_clock.c");
    let built = Command::new("cc")
        .args(["-shared", "-fPIC", "-O2", "-o"])
        .args([&library, &source])
        .status();
    assert!(built.unwrap().success());
    // SAFETY: this is the only test of the process, and no thread of it runs
    // yet that reads the environment.
    unsafe {
        // How long the helper processes of the harness may live.
        std::env::set_var(
            "VMLAB_HV_TEST_PROCESS_TIMEOUT_SECS",
            (seconds + 180).to_string(),
        );
        std::env::set_var("XDG_RUNTIME_DIR", path);
        std::env::set_var("PIPEWIRE_RUNTIME_DIR", path);
        std::env::set_var("PIPEWIRE_REMOTE", "pipewire-0");
    }
    let mut server = SilentPipeWire::start_with(path, |command| {
        command
            .env("LD_PRELOAD", &library)
            .env("SKEW_PPM", ppm.to_string());
    });
    log::set_logger(&PULLS).unwrap();
    log::set_max_level(log::LevelFilter::Debug);

    let host = PipeWireHost::new("vmlab.test.clocks", "two clocks").unwrap();
    let host: std::sync::Arc<dyn HostAudio> = if follow {
        std::sync::Arc::new(host)
    } else {
        std::sync::Arc::new(Plain(host))
    };
    let mut device = UsbAudio::new("s", host);
    device.control(SetupPacket::from_bytes([0, 9, 1, 0, 0, 0, 0, 0]), &[]);
    play(&mut device, seconds);
    std::thread::sleep(Duration::from_millis(500));
    server.stop_recording();

    // A second sound, whose sink goes away and comes back.
    let second = path.join("second.raw");
    std::thread::scope(|scope| {
        let away = scope.spawn(|| {
            std::thread::sleep(Duration::from_secs(5));
            sink_goes_away(path, Duration::from_secs(3));
            record(path, &second, Duration::from_secs(20));
        });
        play(&mut device, 40);
        away.join().unwrap();
    });

    let first = path.join("playback.rendered");
    if let Some(keep) = std::env::var_os("VMLAB_CLOCK_KEEP").map(PathBuf::from) {
        std::fs::copy(&first, keep.join("tone.raw")).unwrap();
        std::fs::copy(&second, keep.join("second.raw")).unwrap();
        std::fs::write(keep.join("pulls.log"), &*PULLS.0.lock().unwrap()).unwrap();
    }
    let (text, whole) = judge(&first, 0.0);
    eprintln!("{ppm} ppm, follow {follow}: {text}");
    // The return itself is a gap, and what waited is left out.
    let (again, back) = judge(&second, 2.0);
    eprintln!("after the sink came back: {again}");
    assert!(whole && back);
}
