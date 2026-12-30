//! Host `ffmpeg` (D2, D15): where it is, whether it has the encoder a format
//! needs, the argv a recording runs it with, and the child itself.
//!
//! Discovery and the encoder check are decisions over data (ADR-0003): the
//! configured path, what is on `PATH` and what `ffmpeg -encoders` printed go
//! in, a path or a refusal comes out. Only [`probe`] and [`Encoder`] touch
//! the host.

use std::collections::{BTreeSet, VecDeque};
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use tokio::io::{AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::unix::pipe;
use tokio::process::{Child, ChildStdin, Command};
use tokio::task::JoinSet;

use super::sound::RATE;
use super::{Format, Settings};

/// Per video, independent of the lab disk watchdog and optional duration.
/// ffmpeg checks -fs between packets and still writes the trailer.
pub(super) const MAX_VIDEO_BYTES: u64 = 8 * 1024 * 1024 * 1024;

/// Where ffmpeg finds the sound.
const SOUND_FD: i32 = 3;

const WRITE_IDLE_TIMEOUT: Duration = Duration::from_secs(10);
const TRAILER_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// What a recording start knows about the host's ffmpeg.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Availability {
    /// The binary, from the host config's `ffmpeg` key or `PATH`.
    pub ffmpeg: Option<PathBuf>,
    /// Encoder names `ffmpeg -encoders` listed.
    pub encoders: BTreeSet<String>,
}

/// The `ffmpeg` to run: the host config's `ffmpeg` key when set, else the
/// first `ffmpeg` on `PATH` as `on_path` finds it.
pub fn locate(
    configured: Option<&Path>,
    on_path: impl Fn(&str) -> Option<PathBuf>,
) -> Option<PathBuf> {
    configured
        .map(Path::to_path_buf)
        .or_else(|| on_path("ffmpeg"))
}

/// The video encoder names in `ffmpeg -encoders` output: each entry is a flags
/// column, the name, then a description.
pub fn parse_encoders(listing: &str) -> BTreeSet<String> {
    parse_kind(listing, 'V')
}

/// As [`parse_encoders`], for sound.
pub fn parse_sound_encoders(listing: &str) -> BTreeSet<String> {
    parse_kind(listing, 'A')
}

fn parse_kind(listing: &str, kind: char) -> BTreeSet<String> {
    listing
        .lines()
        .skip_while(|l| !l.trim_start().starts_with("------"))
        .skip(1)
        .filter_map(|l| {
            let mut cols = l.split_whitespace();
            let flags = cols.next()?;
            let name = cols.next()?;
            (flags.len() == 6 && flags.starts_with(kind)).then(|| name.to_string())
        })
        .collect()
}

/// Whether a recording in `format` can start on this host, and with which
/// binary. The refusal names both discovery routes and the missing encoder.
pub fn check(avail: &Availability, format: Format) -> Result<PathBuf, String> {
    let Some(ffmpeg) = avail.ffmpeg.as_ref() else {
        return Err(
            "recording needs ffmpeg: none found on PATH, and the host config (config.wcl) \
             names none under `ffmpeg`"
                .to_string(),
        );
    };
    let needed = format.encoder();
    if !avail.encoders.contains(needed) {
        return Err(format!(
            "recording a .{} needs the `{needed}` encoder, which `{} -encoders` does not list; \
             install an ffmpeg built with it, or point the host config's `ffmpeg` key at one",
            format.extension(),
            ffmpeg.display()
        ));
    }
    Ok(ffmpeg.clone())
}

/// The encoder that `format` needs for the sound of the guest, on an ffmpeg
/// that [`check`] has passed.
pub fn check_sound(avail: &Availability, format: Format) -> Result<(), String> {
    let needed = format.sound_encoder();
    if avail.encoders.contains(needed) {
        return Ok(());
    }
    Err(format!(
        "recording the sound of a VM in a .{} needs the `{needed}` encoder, which `{} -encoders` \
         does not list; install an ffmpeg built with it, point the host config's `ffmpeg` key at \
         one, or record without the sound (`--no-audio`)",
        format.extension(),
        avail
            .ffmpeg
            .as_deref()
            .unwrap_or(Path::new("ffmpeg"))
            .display()
    ))
}

/// Find ffmpeg (host config, then `PATH`) and ask it for its encoders.
pub async fn probe(configured: Option<&Path>) -> Availability {
    let ffmpeg = locate(configured, on_path);
    let encoders = match &ffmpeg {
        Some(bin) => match Command::new(bin)
            .args(["-hide_banner", "-encoders"])
            .stdin(Stdio::null())
            .output()
            .await
        {
            Ok(out) => {
                let listing = String::from_utf8_lossy(&out.stdout);
                &parse_encoders(&listing) | &parse_sound_encoders(&listing)
            }
            Err(_) => BTreeSet::new(),
        },
        None => BTreeSet::new(),
    };
    Availability { ffmpeg, encoders }
}

fn on_path(bin: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|path| {
        std::env::split_paths(&path)
            .map(|dir| dir.join(bin))
            .find(|p| p.is_file())
    })
}

/// The `ffmpeg` invocation a recording runs, as a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncoderPlan {
    pub program: PathBuf,
    pub args: Vec<OsString>,
}

impl EncoderPlan {
    /// Raw `rgb24` frames of `settings.size` at `settings.fps` on stdin,
    /// encoded into `output` in the settings' format.
    pub fn new(ffmpeg: &Path, settings: &Settings, output: &Path) -> Self {
        Self::plan(ffmpeg, settings, output, false)
    }

    /// As [`EncoderPlan::new`], with the track of [`super::sound`] on
    /// descriptor [`SOUND_FD`].
    pub fn with_sound(ffmpeg: &Path, settings: &Settings, output: &Path) -> Self {
        Self::plan(ffmpeg, settings, output, true)
    }

    fn plan(ffmpeg: &Path, settings: &Settings, output: &Path, sound: bool) -> Self {
        let mut args: Vec<OsString> = [
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-y",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgb24",
            "-s",
            &settings.size.to_string(),
            "-r",
            &settings.fps.to_string(),
            "-i",
            "pipe:0",
        ]
        .iter()
        .map(OsString::from)
        .collect();
        if sound {
            args.extend(
                [
                    // The format is known, so ffmpeg must not wait for more
                    // of the track to learn it.
                    "-probesize",
                    "32",
                    "-analyzeduration",
                    "0",
                    "-thread_queue_size",
                    "1024",
                    "-f",
                    "s16le",
                    "-ar",
                    &RATE.to_string(),
                    "-ac",
                    "2",
                    "-i",
                    &format!("pipe:{SOUND_FD}"),
                    "-map",
                    "0:v",
                    "-map",
                    "1:a",
                    "-c:a",
                    settings.format.sound_encoder(),
                    "-b:a",
                    "160k",
                ]
                .iter()
                .map(OsString::from),
            );
        } else {
            args.push("-an".into());
        }
        match settings.format {
            Format::Mp4 => args.extend(
                [
                    "-c:v",
                    "libx264",
                    "-preset",
                    "veryfast",
                    "-crf",
                    "23",
                    "-pix_fmt",
                    "yuv420p",
                    // Commit a fragment at least once per second of video.
                    // Avoid frame reordering shifting the first timestamp.
                    "-g",
                    &settings.fps.to_string(),
                    "-bf",
                    "0",
                    "-movflags",
                    "+frag_keyframe+empty_moov+default_base_moof",
                    "-flush_packets",
                    "1",
                ]
                .iter()
                .map(OsString::from),
            ),
            Format::Webm => args.extend(
                [
                    "-c:v",
                    "libvpx-vp9",
                    "-deadline",
                    "realtime",
                    "-cpu-used",
                    "6",
                    "-row-mt",
                    "1",
                    "-b:v",
                    "0",
                    "-crf",
                    "33",
                    "-pix_fmt",
                    "yuv420p",
                ]
                .iter()
                .map(OsString::from),
            ),
        }
        args.push("-r".into());
        args.push(settings.fps.to_string().into());
        args.push("-fs".into());
        args.push(MAX_VIDEO_BYTES.to_string().into());
        args.push(output.into());
        Self {
            program: ffmpeg.to_path_buf(),
            args,
        }
    }
}

/// A running ffmpeg taking frames on stdin.
pub struct Encoder {
    child: Child,
    stdin: Option<ChildStdin>,
    stderr: JoinSet<Vec<u8>>,
    output: PathBuf,
}

impl Encoder {
    /// Spawn the plan. The output's parent directory is created.
    pub fn spawn(plan: &EncoderPlan, output: &Path) -> Result<Self> {
        Self::spawn_command(Command::new(&plan.program), plan, output)
    }

    /// Spawn a plan with sound, and give the end of the pipe that takes it.
    pub fn spawn_with_sound(plan: &EncoderPlan, output: &Path) -> Result<(Self, pipe::Sender)> {
        use command_fds::CommandFdExt as _;

        let (reader, writer) = std::io::pipe().context("a pipe for the sound")?;
        let writer = pipe::Sender::from_owned_fd(writer.into())?;
        let mut command = std::process::Command::new(&plan.program);
        command
            .fd_mappings(vec![command_fds::FdMapping {
                parent_fd: reader.into(),
                child_fd: SOUND_FD,
            }])
            .map_err(|e| anyhow!("the pipe for the sound: {e:?}"))?;
        // The command, and the reading end in it, end with the call: when
        // ffmpeg is gone a write fails.
        Ok((Self::spawn_command(command.into(), plan, output)?, writer))
    }

    fn spawn_command(mut command: Command, plan: &EncoderPlan, output: &Path) -> Result<Self> {
        if let Some(parent) = output.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating {}", parent.display()))?;
        }
        let mut child = command
            .args(&plan.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("starting {}", plan.program.display()))?;
        let stdin = child.stdin.take();
        // Drain during both frame writes and trailer generation. JoinSet
        // aborts the reader if a timeout drops the encoder.
        let mut stderr = JoinSet::new();
        let mut pipe = child.stderr.take().expect("ffmpeg stderr is piped");
        stderr.spawn(async move {
            const DIAGNOSTIC_LIMIT: usize = 16 * 1024;
            let mut diagnostic = VecDeque::<u8>::new();
            let mut chunk = [0; 4096];
            while let Ok(n) = pipe.read(&mut chunk).await {
                if n == 0 {
                    break;
                }
                let excess = (diagnostic.len() + n).saturating_sub(DIAGNOSTIC_LIMIT);
                diagnostic.drain(..excess);
                diagnostic.extend(&chunk[..n]);
            }
            diagnostic.into()
        });
        Ok(Self {
            child,
            stdin,
            stderr,
            output: output.to_path_buf(),
        })
    }

    /// Feed one frame while ffmpeg continues to accept bytes.
    pub async fn write_frame(&mut self, rgb: &[u8]) -> io::Result<()> {
        let stdin = self.stdin.as_mut().ok_or_else(|| {
            io::Error::new(io::ErrorKind::BrokenPipe, "ffmpeg stdin already closed")
        })?;
        write_frame_with_progress(stdin, rgb).await
    }

    /// ffmpeg can reach -fs between writes, even during an idle cut.
    pub(super) async fn wait_for_exit(&mut self) -> io::Result<()> {
        self.child.wait().await.map(|_| ())
    }

    /// Close stdin so ffmpeg writes its trailer, and wait for it.
    pub async fn finish(mut self) -> Result<PathBuf> {
        drop(self.stdin.take());
        tokio::time::timeout(TRAILER_TIMEOUT, async {
            let status = self.child.wait().await.context("waiting for ffmpeg")?;
            if !status.success() {
                let stderr = self
                    .stderr
                    .join_next()
                    .await
                    .and_then(Result::ok)
                    .unwrap_or_default();
                bail!(
                    "ffmpeg exited with {status} while writing {}: {}",
                    self.output.display(),
                    String::from_utf8_lossy(&stderr).trim()
                );
            }
            Ok(())
        })
        .await
        .with_context(|| format!("ffmpeg timed out finalising {}", self.output.display()))??;
        Ok(self.output)
    }
}

async fn write_frame_with_progress(
    stdin: &mut (impl AsyncWrite + Unpin),
    mut rgb: &[u8],
) -> io::Result<()> {
    while !rgb.is_empty() {
        let n = tokio::time::timeout(WRITE_IDLE_TIMEOUT, stdin.write(rgb))
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "encoder made no progress"))??;
        if n == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        rgb = &rgb[n..];
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::{RecordOptions, Size};

    #[tokio::test(start_paused = true)]
    async fn slow_frame_write_can_finish_while_making_progress() {
        let (mut stdin, mut reader) = tokio::io::duplex(1);
        let started = tokio::time::Instant::now();
        let read = async {
            let mut frame = [0; 3];
            for byte in &mut frame {
                tokio::time::sleep(Duration::from_secs(6)).await;
                *byte = reader.read_u8().await.unwrap();
            }
            frame
        };
        let write = async {
            write_frame_with_progress(&mut stdin, b"rgb").await.unwrap();
            assert!(started.elapsed() > WRITE_IDLE_TIMEOUT);
        };
        let ((), read) = tokio::join!(write, read);
        assert_eq!(&read, b"rgb");
    }

    const LISTING: &str = "Encoders:
 V..... = Video
 A..... = Audio
 ------
 V....D libx264              libx264 H.264 / AVC / MPEG-4 AVC / MPEG-4 part 10 (codec h264)
 V....D libvpx-vp9           libvpx VP9 (codec vp9)
 A....D aac                  AAC (Advanced Audio Coding)
";

    fn avail(ffmpeg: Option<&str>, encoders: &[&str]) -> Availability {
        Availability {
            ffmpeg: ffmpeg.map(PathBuf::from),
            encoders: encoders.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn the_host_config_wins_over_path() {
        let cfg = PathBuf::from("/opt/ffmpeg/bin/ffmpeg");
        assert_eq!(
            locate(Some(&cfg), |_| Some(PathBuf::from("/usr/bin/ffmpeg"))),
            Some(cfg)
        );
        assert_eq!(
            locate(None, |b| Some(PathBuf::from("/usr/bin").join(b))),
            Some(PathBuf::from("/usr/bin/ffmpeg"))
        );
        assert_eq!(locate(None, |_| None), None);
    }

    #[test]
    fn encoders_are_read_from_the_listing() {
        let enc = parse_encoders(LISTING);
        assert!(enc.contains("libx264") && enc.contains("libvpx-vp9"));
        assert!(!enc.contains("aac"), "video encoders only");
    }

    #[test]
    fn the_refusal_names_both_routes_or_the_missing_encoder() {
        let none = check(&Availability::default(), Format::Mp4).unwrap_err();
        assert!(
            none.contains("PATH") && none.contains("`ffmpeg`") && none.contains("config.wcl"),
            "{none}"
        );
        let no_vp9 =
            check(&avail(Some("/usr/bin/ffmpeg"), &["libx264"]), Format::Webm).unwrap_err();
        assert!(
            no_vp9.contains("libvpx-vp9") && no_vp9.contains("-encoders"),
            "{no_vp9}"
        );
        assert_eq!(
            check(&avail(Some("/usr/bin/ffmpeg"), &["libx264"]), Format::Mp4),
            Ok(PathBuf::from("/usr/bin/ffmpeg"))
        );
    }

    #[test]
    fn sound_needs_an_encoder_of_its_own() {
        let listed = parse_sound_encoders(LISTING);
        assert!(listed.contains("aac") && !listed.contains("libx264"));
        let have = avail(Some("/usr/bin/ffmpeg"), &["libx264", "libvpx-vp9", "aac"]);
        assert_eq!(check_sound(&have, Format::Mp4), Ok(()));
        let refused = check_sound(&have, Format::Webm).unwrap_err();
        assert!(
            refused.contains("`libopus`") && refused.contains("--no-audio"),
            "{refused}"
        );
    }

    #[test]
    fn a_plan_with_sound_maps_both_pipes() {
        for (name, codec) in [("out.mp4", "-c:a aac"), ("out.webm", "-c:a libopus")] {
            let s = settings(name, RecordOptions::default());
            let plan = EncoderPlan::with_sound(Path::new("ffmpeg"), &s, Path::new(name));
            let args = joined_args(&plan);
            assert!(
                args.contains("-f s16le -ar 48000 -ac 2 -i pipe:3 -map 0:v -map 1:a"),
                "{args}"
            );
            assert!(args.contains(codec) && !args.contains(" -an "), "{args}");
            assert!(args.ends_with(&format!("-fs 8589934592 {name}")), "{args}");
        }
    }

    fn settings(path: &str, opts: RecordOptions) -> Settings {
        Settings::resolve(Path::new(path), &opts).unwrap()
    }

    fn joined_args(plan: &EncoderPlan) -> String {
        let args = plan.args.join(std::ffi::OsStr::new(" "));
        args.into_string().unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn output_argument_preserves_non_utf8_bytes() {
        use std::os::unix::ffi::OsStrExt;

        for name in ["out.mp4", "out.webm"] {
            let s = settings(name, RecordOptions::default());
            let out = Path::new(std::ffi::OsStr::from_bytes(b"/tmp/\xff")).join(name);
            let plan = EncoderPlan::new(Path::new("ffmpeg"), &s, &out);
            assert_eq!(plan.args.last().unwrap(), out.as_os_str());
        }
    }

    #[test]
    fn mp4_indexes_each_second_without_waiting_for_the_trailer() {
        let s = settings("out.mp4", RecordOptions::default());
        let plan = EncoderPlan::new(Path::new("ffmpeg"), &s, Path::new("out.mp4"));
        let args = joined_args(&plan);
        assert!(args.contains("-g 30 -bf 0"));
        assert!(args.contains("-movflags +frag_keyframe+empty_moov+default_base_moof"));
        assert!(args.contains("-flush_packets 1"));
    }

    #[test]
    fn both_formats_limit_output_bytes_without_a_duration() {
        for name in ["out.mp4", "out.webm"] {
            let s = settings(name, RecordOptions::default());
            let plan = EncoderPlan::new(Path::new("ffmpeg"), &s, Path::new(name));
            let suffix = format!("-fs 8589934592 {name}");
            assert!(joined_args(&plan).ends_with(&suffix));
        }
    }

    #[test]
    fn the_argv_reads_raw_rgb_frames_and_encodes_per_format() {
        let s = settings(
            "/tmp/out.mp4",
            RecordOptions {
                fps: Some(24),
                size: Some(Size::new(1280, 720)),
                ..Default::default()
            },
        );
        let plan = EncoderPlan::new(Path::new("/usr/bin/ffmpeg"), &s, Path::new("/tmp/out.mp4"));
        let joined = joined_args(&plan);
        assert!(
            joined.contains("-f rawvideo -pix_fmt rgb24 -s 1280x720 -r 24 -i pipe:0"),
            "{joined}"
        );
        assert!(
            joined.contains("-c:v libx264") && joined.contains("-pix_fmt yuv420p"),
            "{joined}"
        );
        assert!(joined.ends_with("/tmp/out.mp4"));
        let s = settings("/tmp/out.webm", RecordOptions::default());
        let plan = EncoderPlan::new(Path::new("ffmpeg"), &s, Path::new("/tmp/out.webm"));
        assert!(joined_args(&plan).contains("-c:v libvpx-vp9"));
        assert!(joined_args(&plan).contains("-s 1920x1080 -r 30"));
    }

    #[tokio::test]
    async fn interrupted_mp4_still_decodes_completed_fragments() {
        let Ok(ffmpeg) = check(&probe(None).await, Format::Mp4) else {
            eprintln!("skipping: no ffmpeg with libx264 on this host");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("cut.mp4");
        let s = settings(
            "cut.mp4",
            RecordOptions {
                fps: Some(10),
                size: Some(Size::new(64, 32)),
                ..Default::default()
            },
        );
        let plan = EncoderPlan::new(&ffmpeg, &s, &out);
        let mut enc = Encoder::spawn(&plan, &out).unwrap();
        // Leave ample input for encoder lookahead and pipe buffering.
        for _ in 0..120 {
            enc.write_frame(&[200; 64 * 32 * 3]).await.unwrap();
        }
        enc.child.kill().await.unwrap();
        let decoded = Command::new(ffmpeg)
            .args(["-v", "error", "-i"])
            .arg(out)
            .args(["-frames:v", "10", "-f", "rawvideo"])
            .args(["-pix_fmt", "gray", "pipe:1"])
            .output()
            .await
            .unwrap();
        assert_eq!(decoded.stdout.len(), 10 * 64 * 32, "{:?}", decoded.stderr);
    }

    /// With a real ffmpeg on PATH, a few frames become a file ffprobe reads
    /// back with the right codec, size and length. Skipped cleanly without.
    #[tokio::test]
    async fn real_ffmpeg_writes_a_probeable_file() {
        let avail = probe(None).await;
        let Ok(ffmpeg) = check(&avail, Format::Mp4) else {
            eprintln!("skipping: no ffmpeg with libx264 on this host");
            return;
        };
        if on_path("ffprobe").is_none() {
            eprintln!("skipping: no ffprobe on this host");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("t.mp4");
        let s = settings(
            "t.mp4",
            RecordOptions {
                fps: Some(10),
                size: Some(Size::new(64, 32)),
                ..Default::default()
            },
        );
        let plan = EncoderPlan::new(&ffmpeg, &s, &out);
        let mut enc = Encoder::spawn(&plan, &out).unwrap();
        let frame = vec![200u8; 64 * 32 * 3];
        for _ in 0..20 {
            enc.write_frame(&frame).await.unwrap();
        }
        enc.finish().await.unwrap();

        let probe = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-show_entries",
                "stream=codec_name,width,height:format=duration",
                "-of",
                "json",
            ])
            .arg(&out)
            .output()
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&probe.stdout).unwrap();
        assert_eq!(v["streams"][0]["codec_name"], "h264");
        assert_eq!(v["streams"][0]["width"], 64);
        assert_eq!(v["streams"][0]["height"], 32);
        let dur: f64 = v["format"]["duration"].as_str().unwrap().parse().unwrap();
        assert!((dur - 2.0).abs() < 0.15, "20 frames at 10 fps: {dur}");
    }
}
