//! Which capture path [`Display::grab`] takes, against in-memory frames and
//! input capabilities and the fake RFB server.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::Result;
use image::RgbImage;

use super::{Display, DisplayHost};
use crate::labd::hypervisor::{Frames, Input};
use crate::profiles::InputTransport;
use crate::vnc::fake::{self, FakeRfb, pattern, raw_rect, update};

/// How the fake frames capability answers `capture`.
#[derive(Clone)]
enum Capture {
    /// Return this image.
    Image(RgbImage),
    /// Fail with this message.
    Fails(&'static str),
}

/// The machine's frames and input capabilities, in memory, counting the
/// captures it was asked for.
struct FakeCaps {
    keys: Mutex<Vec<Vec<String>>>,
    pressed: tokio::sync::Notify,
    released: tokio::sync::Notify,
    answer: Capture,
    dumps: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl Frames for FakeCaps {
    async fn capture(&self) -> Result<RgbImage> {
        self.dumps.fetch_add(1, Ordering::SeqCst);
        match &self.answer {
            Capture::Image(img) => Ok(img.clone()),
            Capture::Fails(desc) => anyhow::bail!("{desc}"),
        }
    }
}

#[async_trait::async_trait]
impl Input for FakeCaps {
    async fn send_keys(&self, keys: &[&str]) -> Result<()> {
        self.keys
            .lock()
            .unwrap()
            .push(keys.iter().map(|k| k.to_string()).collect());
        Ok(())
    }
    async fn pointer_to(&self, _x: u32, _y: u32) -> Result<()> {
        Ok(())
    }

    async fn pointer_in_frame(&self, _x: u32, _y: u32, _width: u32, _height: u32) -> Result<()> {
        Ok(())
    }
    async fn button(&self, _button: &str, down: bool) -> Result<()> {
        if down {
            self.pressed.notify_one();
        } else {
            self.released.notify_one();
        }
        Ok(())
    }
}

struct FakeHost {
    dir: tempfile::TempDir,
    caps: Option<Arc<FakeCaps>>,
    frames: Option<Arc<dyn Frames>>,
    vnc: PathBuf,
    gl: bool,
    native: bool,
    transport: InputTransport,
    opens: Mutex<usize>,
    tap: Arc<crate::record::InputTap>,
}

impl FakeHost {
    /// The machine's capabilities, counted per open — what a running VM
    /// hands its display.
    fn caps(&self) -> Result<Arc<FakeCaps>> {
        *self.opens.lock().unwrap() += 1;
        self.caps
            .clone()
            .ok_or_else(|| anyhow::anyhow!("no capabilities"))
    }
}

#[async_trait::async_trait]
impl DisplayHost for FakeHost {
    fn name(&self) -> &str {
        "fake"
    }
    async fn input(&self) -> Result<Arc<dyn Input>> {
        Ok(self.caps()?)
    }
    async fn frames(&self) -> Result<Arc<dyn Frames>> {
        if let Some(frames) = &self.frames {
            return Ok(frames.clone());
        }
        Ok(self.caps()?)
    }
    fn vnc_sock(&self) -> PathBuf {
        self.vnc.clone()
    }
    fn input_transport(&self) -> InputTransport {
        self.transport
    }
    fn stream_source(&self) -> crate::record::StreamSource {
        if self.native {
            crate::record::StreamSource::Native(self.dir.path().join("display.sock"))
        } else {
            crate::record::StreamSource::Vnc(self.vnc.clone())
        }
    }
    fn gl_display(&self) -> bool {
        self.gl
    }

    fn input_tap(&self) -> Arc<crate::record::InputTap> {
        self.tap.clone()
    }
}

/// A display whose frames capability answers `capture` with `answer` and
/// whose VNC serves `vnc_img`. Returns the fake RFB server for its message
/// log.
fn display(
    gl: bool,
    answer: Capture,
    vnc_img: &RgbImage,
) -> (Display, Arc<FakeHost>, FakeRfb, Arc<AtomicUsize>) {
    let dir = tempfile::tempdir().unwrap();
    let dumps = Arc::new(AtomicUsize::new(0));
    let (w, h) = (vnc_img.width() as u16, vnc_img.height() as u16);
    let rfb = fake::spawn(w, h, vec![update(&[raw_rect(vnc_img, 0, 0, w, h)])]);
    let host = Arc::new(FakeHost {
        dir,
        caps: Some(Arc::new(FakeCaps {
            keys: Mutex::default(),
            pressed: tokio::sync::Notify::new(),
            released: tokio::sync::Notify::new(),
            answer,
            dumps: dumps.clone(),
        })),
        frames: None,
        vnc: rfb.path.clone(),
        gl,
        native: false,
        transport: InputTransport::Qmp,
        opens: Mutex::new(0),
        tap: Arc::default(),
    });
    (Display::new(host.clone()), host, rfb, dumps)
}

/// The image the frames capability returns, distinct from the VNC one so a
/// test can tell which path produced its result.
fn frames_image() -> RgbImage {
    RgbImage::from_pixel(6, 4, image::Rgb([200, 10, 10]))
}

#[derive(Default)]
struct GatedFrames {
    calls: AtomicUsize,
    finish_second: tokio::sync::Notify,
    return_from_capture: [tokio::sync::Notify; 2],
}

#[async_trait::async_trait]
impl Frames for GatedFrames {
    async fn capture(&self) -> Result<RgbImage> {
        let call = self.calls.fetch_add(1, Ordering::Relaxed);
        if call == 1 {
            self.finish_second.notified().await;
        }
        self.return_from_capture[call].notified().await;
        Ok(frames_image())
    }
}

#[tokio::test]
async fn concurrent_captures_need_no_scratch_files() {
    use std::future::Future;
    use std::task::{Context, Waker};

    let mut captures = Vec::new();
    for finish_second_before_first_reads in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let capture_dir = dir.path().to_path_buf();
        let frames = Arc::new(GatedFrames::default());
        let display = Display::new(Arc::new(FakeHost {
            dir,
            caps: None,
            frames: Some(frames.clone()),
            vnc: PathBuf::new(),
            gl: false,
            native: false,
            transport: InputTransport::Qmp,
            opens: Mutex::new(0),
            tap: Arc::default(),
        }));
        let mut first = std::pin::pin!(display.grab());
        let mut second = std::pin::pin!(display.grab());
        let mut cx = Context::from_waker(Waker::noop());
        assert!(first.as_mut().poll(&mut cx).is_pending());
        assert!(second.as_mut().poll(&mut cx).is_pending());

        assert_eq!(std::fs::read_dir(&capture_dir).unwrap().count(), 0);
        if finish_second_before_first_reads {
            frames.finish_second.notify_one();
            assert!(second.as_mut().poll(&mut cx).is_pending());
        }
        frames.return_from_capture[0].notify_one();
        let first = first.await;
        frames.finish_second.notify_one();
        frames.return_from_capture[1].notify_one();
        let second = second.await;
        let scratch_entries = std::fs::read_dir(capture_dir).unwrap().count();
        captures.push((first, second, scratch_entries));
    }
    let expected = frames_image();
    assert!(
        captures.iter().all(|(first, second, scratch_entries)| {
            matches!(first, Ok(img) if *img == expected)
                && matches!(second, Ok(img) if *img == expected)
                && *scratch_entries == 0
        }),
        "{captures:?}"
    );
}

#[tokio::test]
async fn native_gl_capture_uses_guest_frames_even_with_vnc_available() {
    let (d, mut host, rfb, dumps) = display(true, Capture::Image(frames_image()), &pattern(10, 6));
    drop(d);
    Arc::get_mut(&mut host).unwrap().native = true;
    let d = Display::new(host.clone());
    let out = host.dir.path().join("nested/screen.png");
    d.screenshot(&out).await.unwrap();
    assert_eq!(crate::vision::load_screen(&out).unwrap(), frames_image());
    assert_eq!(dumps.load(Ordering::SeqCst), 1);
    assert!(rfb.received.lock().unwrap().is_empty());
}

/// A VNC-streamed GL display still reads back over RFB.
#[tokio::test]
async fn grab_reads_a_gl_display_over_vnc() {
    let vnc_img = pattern(10, 6);
    let (d, host, _rfb, dumps) = display(true, Capture::Image(frames_image()), &vnc_img);

    assert_eq!(d.grab().await.unwrap(), vnc_img);
    assert_eq!(dumps.load(Ordering::SeqCst), 0);
    assert_eq!(*host.opens.lock().unwrap(), 0);
}

/// A 2D display is captured by the frames capability and VNC is not touched.
#[tokio::test]
async fn grab_uses_the_frames_capability_for_a_2d_display() {
    let (d, _host, rfb, dumps) = display(false, Capture::Image(frames_image()), &pattern(10, 6));

    assert_eq!(d.grab().await.unwrap(), frames_image());
    assert_eq!(dumps.load(Ordering::SeqCst), 1);
    assert!(rfb.received.lock().unwrap().is_empty());
}

/// A capture failure is returned as-is, without a VNC attempt.
#[tokio::test]
async fn grab_does_not_fall_back_to_vnc_on_a_capture_error() {
    let (d, _host, rfb, _dumps) = display(false, Capture::Fails("device busy"), &pattern(4, 4));

    let err = format!("{:#}", d.grab().await.unwrap_err());
    assert!(err.contains("device busy"), "{err}");
    assert!(rfb.received.lock().unwrap().is_empty());
}

/// Every input the display sends is published to its tap, with the
/// coordinates it had: a click that names a point is one click, not a move
/// and a click.
#[tokio::test]
async fn inputs_are_published_to_the_tap() {
    use crate::record::InputEvent;
    let (d, host, _rfb, _dumps) = display(false, Capture::Image(frames_image()), &frames_image());
    let mut rx = host.tap.attach();
    d.send_keys("ctrl-c").await.unwrap();
    d.type_text("hi", 0).await.unwrap();
    d.mouse_move(3, 4).await.unwrap();
    d.mouse_click("left", Some((5, 6))).await.unwrap();
    d.mouse_click("right", None).await.unwrap();
    d.mouse_drag(1, 1, 2, 2).await.unwrap();
    let mut got = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        got.push(ev.event);
    }
    assert_eq!(
        got,
        vec![
            InputEvent::Keys {
                chord: "ctrl-c".into()
            },
            InputEvent::Text,
            InputEvent::Move { x: 3, y: 4 },
            InputEvent::Click {
                button: "left".into(),
                x: Some(5),
                y: Some(6)
            },
            InputEvent::Click {
                button: "right".into(),
                x: None,
                y: None
            },
            InputEvent::Drag {
                x1: 1,
                y1: 1,
                x2: 2,
                y2: 2
            },
        ]
    );
}

#[tokio::test]
async fn cancelled_click_and_drag_still_release_the_button() {
    let (d, host, _, _) = display(false, Capture::Image(frames_image()), &frames_image());
    let caps = host.caps().unwrap();
    for drag in [false, true] {
        tokio::select! {
            result = async {
                if drag {
                    d.mouse_drag(1, 1, 2, 2).await
                } else {
                    d.mouse_click("left", None).await
                }
            } => panic!("gesture ended before cancellation: {result:?}"),
            _ = caps.pressed.notified() => {}
        }
        tokio::time::timeout(std::time::Duration::from_secs(2), caps.released.notified())
            .await
            .expect("button release after cancellation");
    }
}

#[tokio::test]
async fn a_native_display_routes_a_vnc_profile_through_its_input_capability() {
    let (mut d, mut host, rfb, dumps) =
        display(false, Capture::Fails("inactive display"), &frames_image());
    drop(d);
    let h = Arc::get_mut(&mut host).unwrap();
    h.native = true;
    h.transport = InputTransport::Vnc;
    d = Display::new(host.clone());
    d.send_keys("ctrl-c").await.unwrap();
    d.type_text("Hi", 0).await.unwrap();
    let caps = host.caps().unwrap();
    assert_eq!(caps.keys.lock().unwrap()[1], ["shift", "h"]);
    d.mouse_move(1, 2).await.unwrap();
    d.mouse_click("left", Some((2, 1))).await.unwrap();
    d.mouse_drag(1, 1, 2, 2).await.unwrap();
    assert_eq!(dumps.load(Ordering::SeqCst), 0);
    assert!(*host.opens.lock().unwrap() >= 5);
    assert!(rfb.received.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_vnc_streamed_display_keeps_vnc_input_for_a_vnc_profile() {
    let (d, mut host, rfb, _) = display(false, Capture::Image(frames_image()), &frames_image());
    drop(d);
    Arc::get_mut(&mut host).unwrap().transport = InputTransport::Vnc;
    let d = Display::new(host.clone());
    assert!(d.input_vnc());
    d.send_keys("ctrl-c").await.unwrap();
    assert_eq!(*host.opens.lock().unwrap(), 0);
    assert!(!rfb.received.lock().unwrap().is_empty());
}
