//! A guest that plays a tone while its screen is white, recorded with the
//! real ffmpeg, and the file measured.

use super::*;
use crate::hvdisplay::fake::{self, FakeDisplay, FakeSound};
use crate::record::encoder::{check, check_sound, probe};
use crate::record::{Format, RecordOptions, Size};

const FPS: u32 = 20;
const TONE: f64 = 440.0;

/// ffmpeg, when this host can do the whole measurement.
async fn ffmpeg(format: Format) -> Option<PathBuf> {
    let avail = probe(None).await;
    let ffmpeg = check(&avail, format).ok()?;
    check_sound(&avail, format).ok()?;
    let probe = tokio::process::Command::new("ffprobe")
        .arg("-version")
        .output();
    probe.await.ok()?;
    Some(ffmpeg)
}

/// A guest of 128x64 whose screen is white, and that plays its tone, for the
/// first half second of every `period`. The tone goes on in the same phase.
/// It comes in pieces of `piece` samples: those of a Windows guest are tiny.
/// Sound and picture have the time when they are due, as from a sound card,
/// so that a late thread of a busy host makes no break of its own.
struct Guest {
    display: Arc<FakeDisplay>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Guest {
    fn start() -> Self {
        Self::start_every(Duration::from_secs(1), 480)
    }

    fn start_every(period: Duration, piece: usize) -> Self {
        let period = period.as_millis() as u32 / 10;
        let display = Arc::new(fake::spawn(128, 64));
        let sound: Arc<FakeSound> = display.sound();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (screen, over) = (display.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            let start = Instant::now();
            let start_ns = fake::now_ns();
            let mut white = false;
            for i in 0u32.. {
                // 10 ms at a time.
                let due = start + Duration::from_millis(10) * i;
                let due_ns = start_ns + u64::from(i) * 10_000_000;
                std::thread::sleep(due.saturating_duration_since(Instant::now()));
                if over.load(std::sync::atomic::Ordering::SeqCst) {
                    return;
                }
                let on = i % period < 50;
                if on != white {
                    white = on;
                    let full = vmlab_hv_display::Rect {
                        x: 0,
                        y: 0,
                        width: 128,
                        height: 64,
                    };
                    let value = if on { 255 } else { 0 };
                    let pixels = vec![value; 128 * 64 * 4];
                    screen.show_at(due_ns, 128, 64, pixels, vec![full]);
                }
                if on {
                    let tone: Vec<i16> = (0..480)
                        .map(|n| {
                            let t = f64::from(i * 480 + n) / 48_000.0;
                            (16_000.0 * (std::f64::consts::TAU * TONE * t).sin()) as i16
                        })
                        .collect();
                    for (n, samples) in tone.chunks(piece).enumerate() {
                        let after = (n * piece) as u64 * 1_000_000_000 / 48_000;
                        sound.play_at(due_ns + after, samples.iter().copied());
                    }
                }
            }
        });
        Self {
            display,
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for Guest {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = self.thread.take().unwrap().join();
    }
}

fn spec(guest: &Guest, output: &std::path::Path, ffmpeg: PathBuf) -> RecorderSpec {
    let options = RecordOptions {
        fps: Some(FPS),
        size: Some(Size::new(64, 32)),
        ..Default::default()
    };
    RecorderSpec {
        source: StreamSource::Native(guest.display.path.clone()),
        output: output.to_path_buf(),
        settings: Settings::resolve(output, &options).unwrap(),
        ffmpeg,
        inputs: mpsc::unbounded_channel().1,
    }
}

async fn decode(file: &std::path::Path, args: &[&str]) -> Vec<u8> {
    let out = tokio::process::Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(file)
        .args(args)
        .arg("pipe:1")
        .output()
        .await
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}

/// The start of a stream of the file, in seconds.
async fn start_time(file: &std::path::Path, stream: &str) -> f64 {
    let out = tokio::process::Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", stream])
        .args(["-show_entries", "stream=start_time", "-of", "csv=p=0"])
        .arg(file)
        .output()
        .await
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    text.trim()
        .parse()
        .unwrap_or_else(|e| panic!("{text}: {e}"))
}

/// When the picture gets white, and the stretches of the tone.
async fn measure(file: &std::path::Path) -> (Vec<f64>, Vec<(f64, f64)>) {
    let start = start_time(file, "v:0").await;
    let gray = decode(file, &["-map", "0:v", "-f", "rawvideo", "-pix_fmt", "gray"]).await;
    let white: Vec<bool> = gray
        .chunks(64 * 32)
        .map(|f| f[16 * 64 + 32] > 128)
        .collect();
    let flashes = (1..white.len())
        .filter(|i| white[*i] && !white[i - 1])
        .map(|i| start + i as f64 / f64::from(FPS))
        .collect();
    let start = start_time(file, "a:0").await;
    let pcm = decode(
        file,
        &["-map", "0:a", "-f", "s16le", "-ar", "48000", "-ac", "1"],
    )
    .await;
    let mut tones: Vec<(usize, usize)> = Vec::new();
    for (i, s) in pcm.as_chunks::<2>().0.iter().enumerate() {
        if i16::from_le_bytes(*s).unsigned_abs() < 3000 {
            continue;
        }
        match tones.last_mut() {
            // A tone of 440 Hz is loud at least each 1.2 ms.
            Some((_, end)) if i - *end < 144 => *end = i,
            _ => tones.push((i, i)),
        }
    }
    let at = |i: usize| start + i as f64 / 48_000.0;
    (
        flashes,
        tones.iter().map(|(a, b)| (at(*a), at(*b))).collect(),
    )
}

/// Every tone but the first and the last is whole, and starts with a flash.
fn in_step(flashes: &[f64], tones: &[(f64, f64)], at_least: usize) {
    let whole = &tones[1..tones.len() - 1];
    assert!(whole.len() >= at_least, "{tones:?}");
    let mut worst: f64 = 0.0;
    for (start, end) in whole {
        assert!((end - start - 0.5).abs() < 0.02, "a break: {tones:?}");
        let flash = flashes
            .iter()
            .map(|f| f - start)
            .min_by(|a, b| a.abs().total_cmp(&b.abs()));
        worst = worst.max(flash.unwrap().abs());
    }
    assert!(worst <= 0.08, "{worst}: {flashes:?} {tones:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_tone_is_in_step_with_the_picture_in_both_formats() {
    for name in ["tone.mp4", "tone.webm"] {
        let Some(ffmpeg) = ffmpeg(Format::from_path(name.as_ref()).unwrap()).await else {
            eprintln!("skipping {name}: this host's ffmpeg lacks an encoder or ffprobe");
            continue;
        };
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join(name);
        let guest = Guest::start();
        let rec = Recorder::start_with_sound(spec(&guest, &output, ffmpeg))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(4500)).await;
        let done = rec.stop().await.unwrap();
        assert_eq!(done.ended_by, None);
        let (flashes, tones) = measure(&output).await;
        in_step(&flashes, &tones, 2);
        // Both tracks are as long as the video.
        let pcm = decode(
            &output,
            &["-map", "0:a", "-f", "s16le", "-ar", "48000", "-ac", "1"],
        );
        let length = pcm.await.len() as f64 / 96_000.0;
        assert!(
            (length - done.duration.as_secs_f64()).abs() < 0.1,
            "{length} {done:?}"
        );
    }
}

/// ffmpeg reads nothing for two seconds. The guest goes on, and nothing of
/// it is missing in the file.
#[tokio::test(flavor = "multi_thread")]
async fn a_slow_ffmpeg_makes_no_break() {
    use std::os::unix::fs::PermissionsExt;

    let Some(ffmpeg) = ffmpeg(Format::Mp4).await else {
        eprintln!("skipping: this host's ffmpeg lacks an encoder or ffprobe");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let slow = dir.path().join("ffmpeg");
    let script = format!(
        "#!/bin/sh\nset -eu\nsleep 2\nexec {} \"$@\"\n",
        ffmpeg.display()
    );
    std::fs::write(&slow, script).unwrap();
    std::fs::set_permissions(&slow, std::fs::Permissions::from_mode(0o700)).unwrap();
    let output = dir.path().join("slow.mp4");
    let guest = Guest::start();
    // Another test's fork can hold the script open for a moment.
    let rec = loop {
        match Recorder::start_with_sound(spec(&guest, &output, slow.clone())).await {
            Ok(rec) => break rec,
            Err(e) if format!("{e:#}").contains("busy") => {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            Err(e) => panic!("{e:#}"),
        }
    };
    tokio::time::sleep(Duration::from_millis(4500)).await;
    rec.stop().await.unwrap();
    let (flashes, tones) = measure(&output).await;
    in_step(&flashes, &tones, 2);
}

/// The stretches of 2 s without sound become half a second in both tracks,
/// and the tones between them stay whole and in step.
#[tokio::test(flavor = "multi_thread")]
async fn an_idle_cut_takes_the_same_out_of_sound_and_picture() {
    let Some(ffmpeg) = ffmpeg(Format::Mp4).await else {
        eprintln!("skipping: this host's ffmpeg lacks an encoder or ffprobe");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("cut.mp4");
    // 1500 pieces a second, about as many as a Windows guest makes.
    let guest = Guest::start_every(Duration::from_millis(2500), 32);
    let mut spec = spec(&guest, &output, ffmpeg);
    spec.settings.compress_idle = Some(Duration::from_secs(1));
    spec.settings.timeline = true;
    let rec = Recorder::start_with_sound(spec).await.unwrap();
    tokio::time::sleep(Duration::from_millis(11_000)).await;
    let done = rec.stop().await.unwrap();
    let (flashes, tones) = measure(&output).await;
    in_step(&flashes, &tones, 2);
    // Tones start 2.5 s apart, less what the cut between them takes out. How
    // much that is depends on when the recorder got the last picture.
    let timeline = std::fs::read(done.timeline.as_ref().unwrap()).unwrap();
    let timeline: serde_json::Value = serde_json::from_slice(&timeline).unwrap();
    let cuts: Vec<Cut> = serde_json::from_value(timeline["cuts"].clone()).unwrap();
    assert_eq!(cuts.len(), tones.len() - 1, "{cuts:?} {tones:?}");
    for (pair, cut) in tones.windows(2).zip(&cuts).skip(1) {
        assert!((cut.kept - 0.5).abs() < 0.001, "{cuts:?}");
        let apart = pair[1].0 - pair[0].0;
        let left = 2.5 - (cut.wall_end - cut.wall_start - cut.kept);
        assert!((apart - left).abs() < 0.02, "{tones:?} {cuts:?}");
    }
    let pcm = decode(
        &output,
        &["-map", "0:a", "-f", "s16le", "-ar", "48000", "-ac", "1"],
    );
    let length = pcm.await.len() as f64 / 96_000.0;
    assert!(
        (length - done.duration.as_secs_f64()).abs() < 0.1,
        "{length} {done:?}"
    );
}

/// The core is busy with a frame. What the guest plays meanwhile is in the
/// track, and the core hears of it as soon as it can.
#[tokio::test(flavor = "multi_thread")]
async fn a_busy_core_costs_no_sound() {
    let display = fake::spawn(32, 16);
    let sound = display.sound();
    let options = RecordOptions {
        compress_idle: Some(0.1),
        ..Default::default()
    };
    let settings = Settings::resolve("x.mp4".as_ref(), &options).unwrap();
    let core = SharedCore(Arc::new(Mutex::new(Core::new(settings))));
    let clock = Clock::start();
    let track = Arc::new(std::sync::Mutex::new(SoundTrack::default()));
    let loud = Arc::new(Loud::default());
    let stream = SoundStream::connect(&display.path).await.unwrap().unwrap();
    let mut tasks = JoinSet::new();
    tasks.spawn(tell(loud.clone(), core.clone()));
    tasks.spawn(hear(
        display.path.clone(),
        stream,
        track.clone(),
        Some(loud),
        clock,
    ));
    let busy = core.0.clone().lock_owned().await;
    // More pieces than wait in the connection: 200 ms, 12 in each.
    for i in 0..200 {
        for _ in 0..12 {
            sound.play([9_000; 4].into_iter());
        }
        let due = clock.started + Duration::from_millis(i);
        tokio::time::sleep_until(due.into()).await;
    }
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut heard = 0;
    while heard < 9_000 && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
        let pcm = track.lock_recover().take(clock.now());
        heard += pcm.as_chunks::<4>().0.iter().filter(|f| f[1] != 0).count();
    }
    drop(busy);
    assert!(heard >= 9_000, "{heard}");
}

/// The recorder comes late to a picture. In the video it is where it was made.
#[tokio::test(flavor = "multi_thread")]
async fn a_late_picture_is_shown_at_its_own_time() {
    let display = fake::spawn(32, 16);
    let options = RecordOptions {
        fps: Some(100),
        size: Some(Size::new(32, 16)),
        ..Default::default()
    };
    let settings = Settings::resolve("x.mp4".as_ref(), &options).unwrap();
    let core = SharedCore(Arc::new(Mutex::new(Core::new(settings))));
    core.apply(|c| c.connected(Duration::ZERO, 32, 16)).await;
    let source = StreamSource::Native(display.path.clone());
    let client = Stream::connect(&source).await.unwrap();
    let clock = Clock::start();
    let (_stop, stopped) = watch::channel(false);
    let mut tasks = JoinSet::new();
    tasks.spawn(read_loop(source, client, core.clone(), clock, stopped));
    tokio::time::sleep(Duration::from_millis(200)).await;
    let busy = core.0.clone().lock_owned().await;
    let full = vmlab_hv_display::Rect {
        x: 0,
        y: 0,
        width: 32,
        height: 16,
    };
    let made = clock.now();
    display.show(32, 16, vec![255; 32 * 16 * 4], vec![full]);
    tokio::time::sleep(Duration::from_millis(500)).await;
    drop(busy);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let frames = core.apply(move |c| c.finish(clock.now())).await;
    let white = frames.iter().position(|f| f.rgb.iter().all(|b| *b == 255));
    let shown = white.expect("a white frame") as f64 / 100.0;
    let late = shown - made.as_secs_f64();
    assert!((-0.02..0.2).contains(&late), "{late}");
}

/// A `vm restart`: both connections go and come back, and the sound after it
/// is in its place.
#[tokio::test(flavor = "multi_thread")]
async fn the_sound_comes_back_in_step_after_a_restart() {
    let Some(ffmpeg) = ffmpeg(Format::Mp4).await else {
        eprintln!("skipping: this host's ffmpeg lacks an encoder or ffprobe");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("restart.mp4");
    let guest = Guest::start();
    let rec = Recorder::start_with_sound(spec(&guest, &output, ffmpeg))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(1700)).await;
    guest.display.vanish();
    tokio::time::sleep(Duration::from_millis(600)).await;
    guest.display.reappear();
    tokio::time::sleep(Duration::from_millis(3500)).await;
    assert!(!rec.is_finished());
    let done = rec.stop().await.unwrap();
    assert!(done.duration >= Duration::from_millis(5000), "{done:?}");
    let (flashes, tones) = measure(&output).await;
    let after: Vec<_> = tones.into_iter().filter(|t| t.0 > 2.9).collect();
    in_step(&flashes, &after, 1);
}

#[tokio::test]
async fn a_machine_that_gives_no_sound_refuses_the_start() {
    let display = fake::spawn(32, 16);
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("x.mp4");
    let refused = Recorder::start_with_sound(RecorderSpec {
        source: StreamSource::Native(display.path.clone()),
        output: output.clone(),
        settings: Settings::resolve(&output, &RecordOptions::default()).unwrap(),
        ffmpeg: PathBuf::from("/nonexistent/ffmpeg"),
        inputs: mpsc::unbounded_channel().1,
    })
    .await
    .err()
    .expect("no sound card");
    assert!(format!("{refused:#}").contains("--no-audio"), "{refused:#}");
}
