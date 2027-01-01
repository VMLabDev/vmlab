//! Clicks of a known time for the test of `monitor_tap` (card #3523).
//!
//! ```text
//! click_source <target-object> <seconds>
//! ```
//!
//! Plays a click each 450 ms, each at another place of its buffer, and
//! prints one line for it with the time of its first frame: the start of the
//! cycle and the place in it.
//!
//! ```text
//! SOURCE <monotonic-ns> <frame-in-buffer>
//! ```

use std::ptr::NonNull;
use std::time::{Duration, Instant};

use pipewire as pw;
use pw::{properties::properties, spa};

const START_TIMEOUT: Duration = Duration::from_secs(5);
const LOOP_TIMEOUT: Duration = Duration::from_millis(5);
const RATE: u32 = 48000;
const EVERY: u64 = 450_000_000;
const LENGTH: usize = 96;
const LOUD: i16 = 8192;

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(target), Ok(seconds)) = (args.next(), args.next().unwrap_or_default().parse::<u64>())
    else {
        eprintln!("usage: click_source <target-object> <seconds>");
        std::process::exit(2);
    };
    if let Err(e) = run(&target, seconds) {
        eprintln!("click-source: {e}");
        std::process::exit(1);
    }
}

/// The clicks so far, the time of the next one, and what is left of one that
/// did not fit into its buffer.
#[derive(Default)]
struct Clicks {
    count: usize,
    next: u64,
    left: usize,
}

/// One dequeued buffer, returned to the stream on drop, as the device
/// backend's ProcessBuffer does.
struct BufferGuard<'a> {
    raw: NonNull<pw::sys::pw_buffer>,
    stream: &'a pw::stream::Stream,
}

impl BufferGuard<'_> {
    fn data(&mut self) -> Option<&mut spa::buffer::Data> {
        // SAFETY: PipeWire owns the header for this dequeue's lifetime.
        let buffer = unsafe { self.raw.as_ref().buffer.as_mut() }?;
        if buffer.n_datas == 0 || buffer.datas.is_null() {
            return None;
        }
        // SAFETY: n_datas guarantees the first spa_data exists; Data is a
        // repr(transparent) wrapper and cannot outlive self.
        let data = unsafe { &mut *buffer.datas.cast::<spa::buffer::Data>() };
        if data.as_raw().chunk.is_null() {
            return None;
        }
        Some(data)
    }
}

impl Drop for BufferGuard<'_> {
    fn drop(&mut self) {
        // SAFETY: exactly the buffer dequeued for this guard.
        unsafe { self.stream.queue_raw_buffer(self.raw.as_ptr()) };
    }
}

fn run(target: &str, seconds: u64) -> Result<(), String> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None).map_err(e)?;
    let context = pw::context::ContextRc::new(&mainloop, None).map_err(e)?;
    let core = context.connect_rc(None).map_err(e)?;
    let stream = pw::stream::StreamBox::new(
        &core,
        "vmlab-click-source",
        properties! {
            "media.type" => "Audio",
            "media.category" => "Playback",
            "media.role" => "Music",
            "node.name" => "vmlab.click.source",
            "node.latency" => "256/48000",
            "target.object" => target,
        },
    )
    .map_err(e)?;
    let _listener = stream
        .add_local_listener_with_user_data(Clicks::default())
        .process(|stream, clicks| {
            let Ok(time) = stream.time() else {
                return;
            };
            // SAFETY: the callback is the only user of the stream's buffers,
            // and the guard returns this one before the callback ends.
            let Some(raw) = NonNull::new(unsafe { stream.dequeue_raw_buffer() }) else {
                return;
            };
            // SAFETY: the buffer is dequeued, and only this callback has it.
            let requested = unsafe { raw.as_ref().requested } as usize;
            let mut guard = BufferGuard { raw, stream };
            let Some(data) = guard.data() else {
                return;
            };
            let Some(bytes) = data.data() else {
                return;
            };
            let (frames, _) = bytes.as_chunks_mut::<4>();
            let count = requested.min(frames.len());
            let frames = &mut frames[..count];
            frames.fill([0; 4]);
            let cycle = time.now().max(0) as u64;
            let mut from = 0;
            if clicks.next == 0 {
                clicks.next = cycle + EVERY;
            } else if cycle >= clicks.next && count != 0 {
                clicks.next += EVERY;
                clicks.left = LENGTH;
                from = clicks.count * 37 % count;
                clicks.count += 1;
                let at = cycle + from as u64 * 1_000_000_000 / u64::from(RATE);
                println!("SOURCE {at} {from}");
            }
            for frame in frames[from..].iter_mut().take(clicks.left) {
                frame[..2].copy_from_slice(&LOUD.to_le_bytes());
                frame[2..].copy_from_slice(&LOUD.to_le_bytes());
            }
            clicks.left -= clicks.left.min(count - from);
            *data.chunk_mut().offset_mut() = 0;
            *data.chunk_mut().stride_mut() = 4;
            *data.chunk_mut().size_mut() = (count * 4) as u32;
        })
        .register()
        .map_err(|e| e.to_string())?;
    let mut info = spa::param::audio::AudioInfoRaw::new();
    info.set_format(spa::param::audio::AudioFormat::S16LE);
    info.set_rate(RATE);
    info.set_channels(2);
    let mut positions = [0; spa::param::audio::MAX_CHANNELS];
    positions[0] = spa::sys::SPA_AUDIO_CHANNEL_FL;
    positions[1] = spa::sys::SPA_AUDIO_CHANNEL_FR;
    info.set_position(positions);
    let pod = spa::pod::Value::Object(spa::pod::Object {
        type_: spa::utils::SpaTypes::ObjectParamFormat.as_raw(),
        id: spa::param::ParamType::EnumFormat.as_raw(),
        properties: info.into(),
    });
    let bytes =
        spa::pod::serialize::PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &pod)
            .map_err(|e| format!("format serialization: {e:?}"))?
            .0
            .into_inner();
    let mut params = [spa::pod::Pod::from_bytes(&bytes).ok_or("invalid format pod")?];
    stream
        .connect(
            spa::utils::Direction::Output,
            None,
            pw::stream::StreamFlags::AUTOCONNECT
                | pw::stream::StreamFlags::MAP_BUFFERS
                | pw::stream::StreamFlags::RT_PROCESS,
            &mut params,
        )
        .map_err(e)?;
    let deadline = Instant::now() + START_TIMEOUT;
    while !matches!(stream.state(), pw::stream::StreamState::Streaming) {
        if Instant::now() >= deadline {
            return Err(format!(
                "the source never streamed (state {:?}, target {target:?})",
                stream.state()
            ));
        }
        if mainloop
            .loop_()
            .iterate(pw::loop_::Timeout::Finite(LOOP_TIMEOUT))
            < 0
        {
            return Err("mainloop failed".into());
        }
    }
    let deadline = Instant::now() + Duration::from_secs(seconds);
    while Instant::now() < deadline {
        if mainloop
            .loop_()
            .iterate(pw::loop_::Timeout::Finite(LOOP_TIMEOUT))
            < 0
        {
            return Err("mainloop failed".into());
        }
    }
    Ok(())
}

fn e(error: impl std::fmt::Display) -> String {
    format!("PipeWire: {error}")
}
