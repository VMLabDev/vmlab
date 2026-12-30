//! The pure core against scripted event sequences: frames, cuts, timeline.

use std::time::Duration;

use super::{Core, CursorShape, Frame, Later, MOST_LATER};
use crate::record::input::InputEvent;
use crate::record::{Format, Settings, Size};

fn settings(fps: u32, size: Size, compress_idle: Option<f64>) -> Settings {
    Settings {
        format: Format::Mp4,
        fps,
        size,
        compress_idle: compress_idle.map(Duration::from_secs_f64),
        timeline: true,
        max_duration: None,
    }
}

fn secs(s: f64) -> Duration {
    Duration::from_secs_f64(s)
}

/// A `w`x`h` Raw payload of one colour, `B G R x`.
fn solid(w: u16, h: u16, rgb: [u8; 3]) -> Vec<u8> {
    [rgb[2], rgb[1], rgb[0], 0].repeat(w as usize * h as usize)
}

fn pixel(frame: &Frame, size: Size, x: u32, y: u32) -> [u8; 3] {
    let i = ((y * size.width + x) * 3) as usize;
    [frame.rgb[i], frame.rgb[i + 1], frame.rgb[i + 2]]
}

fn all(frame: &Frame, rgb: [u8; 3]) -> bool {
    frame.rgb.as_chunks::<3>().0.iter().all(|p| *p == rgb)
}

const RED: [u8; 3] = [255, 0, 0];
const GREEN: [u8; 3] = [0, 255, 0];
const BLACK: [u8; 3] = [0, 0, 0];

#[test]
fn disabled_timeline_keeps_input_activity_without_event_or_cut_history() {
    let mut opts = settings(10, Size::new(8, 8), Some(1.0));
    opts.timeline = false;
    let mut core = Core::new(opts);
    core.connected(Duration::ZERO, 8, 8);
    core.input(secs(2.05), InputEvent::Move { x: 3, y: 4 });
    core.finish(secs(4.1));
    assert_eq!(core.pointer, Some((3, 4)));
    // Two compressed idle runs separated by one active interval.
    assert_eq!(core.video_duration(), secs(1.1));
    assert!(core.timeline().is_empty());
    assert!(core.cuts().is_empty());
}

/// The pointer moves and vmlab sends an input before a picture arrives that
/// was made earlier. Each is shown from its own time on.
#[test]
fn a_late_picture_keeps_its_place_after_a_pointer_move_and_an_input() {
    let size = Size::new(16, 16);
    let mut core = Core::new(settings(10, size, None));
    core.connected(secs(0.0), 16, 16);
    let shape = CursorShape {
        hotspot: (0, 0),
        width: 1,
        height: 1,
        rgba: vec![0, 255, 0, 255],
    };
    let (x, y) = (3, 3);
    core.later(secs(0.55), Later::Input(InputEvent::Text));
    core.later(
        secs(0.45),
        Later::Pointer {
            x,
            y,
            visible: true,
        },
    );
    core.later(secs(0.45), Later::Cursor(shape));
    core.rect(secs(0.25), 0, 0, 16, 16, &solid(16, 16, RED));
    let frames = core.tick(secs(1.0));
    assert_eq!(frames.len(), 10);
    for (i, frame) in frames.iter().enumerate() {
        let picture = if i < 2 { BLACK } else { RED };
        assert_eq!(pixel(frame, size, 9, 9), picture, "frame {i}");
        let pointer = if i < 4 { picture } else { GREEN };
        assert_eq!(pixel(frame, size, 3, 3), pointer, "frame {i}");
    }
    assert!((core.timeline()[0].at - 0.55).abs() < 0.001);
}

#[test]
fn what_waits_for_its_interval_has_a_limit() {
    let mut core = Core::new(settings(10, Size::new(8, 8), None));
    core.connected(secs(0.0), 8, 8);
    for i in 0..3 * MOST_LATER as u64 {
        core.later(
            Duration::from_millis(i),
            Later::Input(InputEvent::Move { x: i as i64, y: 0 }),
        );
        assert!(core.later.len() <= MOST_LATER);
    }
    core.finish(secs(10.0));
    assert_eq!(core.pointer, Some((3 * MOST_LATER as i64 - 1, 0)));
    core.later(secs(11.0), Later::Input(InputEvent::Text));
    assert!(core.later.is_empty());
}

#[test]
fn clipped_rows_keep_source_stride_and_count_only_changed_pixels() {
    let mut core = Core::new(settings(10, Size::new(4, 2), None));
    core.connected(Duration::ZERO, 4, 2);
    let mut data = solid(3, 1, RED);
    data.extend(solid(1, 1, GREEN));
    data.extend([1, 2, 3]);
    for _ in 0..2 {
        core.rect(Duration::ZERO, 2, 0, 3, 2, &data);
    }
    assert_eq!(core.dirty_area, 3);
    let fb = core.fb.as_ref().unwrap();
    assert_eq!(fb.get_pixel(2, 1).0, GREEN);
    assert_eq!(fb.get_pixel(3, 1).0, BLACK);
}

#[test]
fn truncated_rectangle_does_not_repeat_pixels_at_four_gib() {
    let mut core = Core::new(settings(10, Size::new(8, 4), None));
    // Clip to one column. Row 32768 starts at byte 2^32 in the source.
    core.connected(Duration::ZERO, 1, 32769);
    core.rect(Duration::ZERO, 0, 0, 32768, 32769, &solid(1, 1, RED));
    let fb = core.fb.as_ref().unwrap();
    assert_eq!(fb.get_pixel(0, 0).0, RED);
    assert_eq!(fb.get_pixel(0, 32768).0, BLACK);
}

#[test]
fn native_wait_excludes_initial_time_but_accepts_guest_black() {
    let mut core = Core::new(settings(10, Size::new(8, 4), Some(0.2)));
    core.wait_for_frame();
    core.connected(secs(0.0), 8, 4);
    assert!(core.tick(secs(2.0)).is_empty());
    core.input(secs(2.01), InputEvent::Text);
    assert_eq!(core.timeline()[0].at, 0.0);
    assert_eq!(core.timeline()[0].wall, 2.01);
    core.rect(secs(2.02), 0, 0, 8, 4, &solid(8, 4, BLACK));
    let frames = core.finish(secs(2.1));
    assert_eq!(frames.len(), 1);
    assert!(all(&frames[0], BLACK));
    assert_eq!(core.video_duration(), secs(0.1));
    assert!(core.cuts().is_empty());
}

#[test]
fn native_wait_stopped_without_guest_output_is_playable() {
    let mut core = Core::new(settings(10, Size::new(8, 4), None));
    core.wait_for_frame();
    core.connected(secs(0.0), 8, 4);
    assert!(core.tick(secs(2.0)).is_empty());
    let frames = core.finish(secs(2.0));
    assert_eq!(frames.len(), 1);
    assert!(all(&frames[0], BLACK));
}

/// With nothing arriving, one frame per interval still comes out, black
/// before any screen is known and repeating the last picture after.
#[test]
fn frames_come_out_at_the_constant_rate_whatever_arrives() {
    let size = Size::new(8, 4);
    let mut core = Core::new(settings(10, size, None));
    core.connected(secs(0.0), 8, 4);
    let frames = core.tick(secs(1.0));
    assert_eq!(frames.len(), 10);
    assert!(frames.iter().all(|f| all(f, BLACK)));

    core.rect(secs(1.02), 0, 0, 8, 4, &solid(8, 4, RED));
    let frames = core.tick(secs(1.55));
    assert_eq!(frames.len(), 5, "intervals ending at 1.1 .. 1.5");
    assert!(frames.iter().all(|f| all(f, RED)), "the picture repeats");
    assert_eq!(core.tick(secs(1.55)).len(), 0, "no interval ended");
    assert_eq!(core.video_duration(), secs(1.5));
}

/// A source narrower than the output is scaled up with its aspect kept and
/// centred, black above and below; a `DesktopSize` keeps the old picture
/// until the new one paints, then the new size is fitted on its own.
#[test]
fn the_source_is_scaled_and_letterboxed_into_one_output_size() {
    let size = Size::new(8, 8);
    let mut core = Core::new(settings(10, size, None));
    core.connected(secs(0.0), 4, 2);
    core.rect(secs(0.0), 0, 0, 4, 2, &solid(4, 2, RED));
    let frame = core.tick(secs(0.1)).pop().unwrap();
    for y in 0..8 {
        let expect = if (2..6).contains(&y) { RED } else { BLACK };
        assert_eq!(pixel(&frame, size, 3, y), expect, "row {y}");
    }

    core.desktop_size(secs(0.15), 2, 2);
    let frame = core.tick(secs(0.2)).pop().unwrap();
    assert_eq!(
        pixel(&frame, size, 3, 3),
        RED,
        "old picture holds until pixels arrive"
    );
    core.rect(secs(0.25), 0, 0, 2, 2, &solid(2, 2, GREEN));
    let frame = core.tick(secs(0.3)).pop().unwrap();
    assert!(all(&frame, GREEN), "a square source fills a square output");
}

#[test]
fn overlays_follow_the_held_picture_until_the_first_new_pixel() {
    let size = Size::new(128, 128);
    let mut core = Core::new(settings(10, size, None));
    core.connected(secs(0.0), 128, 32);
    core.rect(secs(0.0), 0, 0, 128, 32, &solid(128, 32, RED));
    core.tick(secs(0.1));
    core.desktop_size(secs(0.11), 128, 128);
    core.rect(secs(0.12), 128, 0, 1, 1, &solid(1, 1, BLACK));
    core.cursor(secs(0.13), dot([0, 255, 0, 255], (0, 0)));
    core.input(
        secs(0.15),
        InputEvent::Click {
            button: "left".into(),
            x: Some(64),
            y: Some(16),
        },
    );
    // The wide picture has 48 rows of padding above it.
    let held = core.tick(secs(0.2)).pop().unwrap();
    assert_eq!(pixel(&held, size, 0, 64), RED);
    assert_eq!(pixel(&held, size, 64, 64), GREEN);
    assert_ne!(pixel(&held, size, 65, 64), RED);
    assert_eq!(pixel(&held, size, 64, 16), BLACK);

    core.rect(secs(0.21), 0, 0, 128, 128, &solid(128, 128, BLACK));
    let new = core.tick(secs(0.3)).pop().unwrap();
    assert_eq!(pixel(&new, size, 64, 64), BLACK);
    assert_eq!(pixel(&new, size, 64, 16), GREEN);
    assert_ne!(pixel(&new, size, 65, 16), BLACK);
}

/// An explicit output size letterboxes the same way.
#[test]
fn an_explicit_size_is_honoured() {
    let size = Size::new(16, 8);
    let mut core = Core::new(settings(10, size, None));
    core.connected(secs(0.0), 4, 4);
    core.rect(secs(0.0), 0, 0, 4, 4, &solid(4, 4, GREEN));
    let frame = core.tick(secs(0.1)).pop().unwrap();
    assert_eq!(frame.rgb.len(), 16 * 8 * 3);
    assert_eq!(pixel(&frame, size, 3, 4), BLACK, "left bar");
    assert_eq!(pixel(&frame, size, 8, 4), GREEN, "picture");
    assert_eq!(pixel(&frame, size, 12, 4), BLACK, "right bar");
}

fn arrow() -> CursorShape {
    // 2x2, opaque white except the bottom-right pixel; hotspot (1, 1).
    CursorShape {
        hotspot: (1, 1),
        width: 2,
        height: 2,
        rgba: vec![
            255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 0, 0, 0, 0,
        ],
    }
}

/// A shape with an empty side has no pixel to draw (review record-vision F1):
/// the frame comes out without a pointer, on the native path and on RFB.
#[test]
fn a_cursor_of_size_zero_draws_nothing() {
    let size = Size::new(32, 16);
    let empty = |width, height| CursorShape {
        hotspot: (0, 0),
        width,
        height,
        rgba: vec![],
    };

    let mut core = Core::new(settings(10, size, None));
    core.connected(secs(0.0), 32, 16);
    core.rect(secs(0.0), 0, 0, 32, 16, &solid(32, 16, GREEN));
    core.cursor(secs(0.1), empty(0, 0));
    core.pointer_state(secs(0.1), 3, 3, true);
    let frames = core.tick(secs(1.0));
    assert!(!frames.is_empty());
    assert!(frames.iter().all(|f| all(f, GREEN)));

    for (width, height) in [(0, 5), (5, 0)] {
        let mut core = Core::new(settings(10, size, None));
        core.connected(secs(0.0), 32, 16);
        core.rect(secs(0.0), 0, 0, 32, 16, &solid(32, 16, GREEN));
        core.rfb_cursor(secs(0.1), empty(width, height));
        core.pointer_state(secs(0.1), 3, 3, true);
        let frames = core.tick(secs(1.0));
        assert!(!frames.is_empty(), "{width}x{height}");
        assert!(frames.iter().all(|f| all(f, GREEN)), "{width}x{height}");
    }
}

/// No pointer is drawn until a cursor shape arrives; then it sits at the last
/// position vmlab sent, offset by the hotspot; a `DesktopSize` and a
/// reconnect forget the shape until the guest defines it again.
#[test]
fn the_pointer_is_drawn_only_with_a_known_shape_at_the_sent_position() {
    let size = Size::new(8, 8);
    let mut core = Core::new(settings(10, size, None));
    core.connected(secs(0.0), 8, 8);
    core.rect(secs(0.0), 0, 0, 8, 8, &solid(8, 8, BLACK));
    core.input(secs(0.01), InputEvent::Move { x: 4, y: 4 });
    let frame = core.tick(secs(0.1)).pop().unwrap();
    assert!(
        all(&frame, BLACK),
        "no cursor rect yet: the pointer is the guest's business"
    );
    assert!(!core.draws_pointer());

    core.cursor(secs(0.11), arrow());
    let frame = core.tick(secs(0.2)).pop().unwrap();
    assert_eq!(
        pixel(&frame, size, 3, 3),
        [255, 255, 255],
        "hotspot (1,1) puts the top-left at (3,3)"
    );
    assert_eq!(pixel(&frame, size, 4, 3), [255, 255, 255]);
    assert_eq!(pixel(&frame, size, 4, 4), BLACK, "transparent cursor pixel");
    assert_eq!(pixel(&frame, size, 5, 5), BLACK);

    core.input(secs(0.21), InputEvent::Move { x: 1, y: 1 });
    let frame = core.tick(secs(0.3)).pop().unwrap();
    assert_eq!(
        pixel(&frame, size, 0, 0),
        [255, 255, 255],
        "moved with the pointer"
    );
    assert_eq!(pixel(&frame, size, 3, 3), BLACK);

    core.desktop_size(secs(0.31), 8, 8);
    assert!(!core.draws_pointer(), "a mode change forgets the shape");
    core.cursor(secs(0.32), arrow());
    core.disconnected(secs(0.33));
    assert!(!core.draws_pointer(), "so does losing the connection");
    core.connected(secs(0.34), 8, 8);
    assert!(!core.draws_pointer());
}

#[test]
fn extreme_pointer_and_click_coordinates_draw_nothing() {
    let mut core = Core::new(settings(10, Size::new(32, 32), None));
    core.connected(Duration::ZERO, 32, 32);
    core.cursor(Duration::ZERO, arrow());
    for (x, y) in [(i64::MAX, 8), (8, i64::MAX), (i64::MIN, 8), (8, i64::MIN)] {
        core.input(Duration::ZERO, InputEvent::Move { x, y });
        assert!(all(&core.compose(Duration::ZERO), BLACK));
    }
    core.input(
        Duration::ZERO,
        InputEvent::Drag {
            x1: i64::MIN,
            y1: i64::MAX,
            x2: i64::MAX,
            y2: i64::MIN,
        },
    );
    assert!(all(&core.compose(Duration::ZERO), BLACK));
}

/// A cursor on a 1x1 screen scales with the picture to about a thousand
/// times its size, nearly all of it outside the frame. Only what lands in the
/// frame is walked: walking the rest took seconds a frame (fuzz-coverage D5,
/// `record_core`), so this test would hang without the clip.
#[test]
fn a_cursor_scaled_far_past_the_frame_draws_only_what_lands_in_it() {
    let size = Size::new(1920, 1080);
    let mut core = Core::new(settings(30, size, None));
    core.connected(Duration::ZERO, 1, 1);
    core.rect(Duration::ZERO, 0, 0, 1, 1, &solid(1, 1, BLACK));
    core.cursor(
        Duration::ZERO,
        CursorShape {
            hotspot: (0, 0),
            width: 64,
            height: 64,
            rgba: vec![255; 64 * 64 * 4],
        },
    );
    core.pointer_state(Duration::ZERO, 0, 0, true);
    let frames = core.tick(secs(0.21));
    let frame = frames.last().expect("frames are due");
    // The 1x1 screen fills a 1080x1080 square at x 420; the cursor's top
    // left is its top left, and the cursor covers the rest of the frame.
    assert_eq!(pixel(frame, size, 419, 0), BLACK, "left bar");
    assert_eq!(pixel(frame, size, 420, 0), [255, 255, 255]);
    assert_eq!(pixel(frame, size, 1919, 1079), [255, 255, 255]);
}

/// A click paints ripple pixels around the click point in the frame that
/// follows it, and they are gone half a second later.
#[test]
fn a_click_ripples_at_its_point() {
    let size = Size::new(64, 64);
    let mut core = Core::new(settings(10, size, None));
    core.connected(secs(0.0), 64, 64);
    core.rect(secs(0.0), 0, 0, 64, 64, &solid(64, 64, BLACK));
    core.input(
        secs(0.05),
        InputEvent::Click {
            button: "left".into(),
            x: Some(32),
            y: Some(32),
        },
    );
    let frame = core.tick(secs(0.1)).pop().unwrap();
    let centre = pixel(&frame, size, 32, 32);
    assert!(
        centre[0] > 90 && centre[1] > 50 && centre[2] == 0,
        "amber at the click point: {centre:?}"
    );
    assert_eq!(pixel(&frame, size, 2, 2), BLACK, "far corner untouched");

    let frames = core.tick(secs(0.7));
    assert!(all(frames.last().unwrap(), BLACK), "faded out after 0.5 s");
    assert!(!all(&frames[0], BLACK), "still visible at 0.2 s");
}

/// With compression on, a run of idle intervals longer than the threshold is
/// cut to half a second; small changes stay idle, a bigger change or any
/// input ends the run.
#[test]
fn idle_stretches_are_cut_and_activity_is_not() {
    let size = Size::new(8, 8);
    // 10 fps, threshold 1 s.
    let mut core = Core::new(settings(10, size, Some(1.0)));
    core.connected(secs(0.0), 100, 100);
    core.rect(secs(0.0), 0, 0, 100, 100, &solid(100, 100, RED));
    let frames = core.tick(secs(0.1));
    assert_eq!(frames.len(), 1, "a full repaint is activity");

    // 3 s of nothing but a caret-sized blink every interval.
    for i in 1..=30 {
        core.rect(
            secs(0.1 + 0.1 * f64::from(i) - 0.05),
            0,
            0,
            8,
            16,
            &solid(8, 16, GREEN),
        );
    }
    let frames = core.tick(secs(3.1));
    assert_eq!(frames.len(), 0, "an open idle run emits nothing yet");

    // Input closes the run: 0.5 s kept, then the active frame.
    core.input(
        secs(3.15),
        InputEvent::Keys {
            chord: "ret".into(),
        },
    );
    let frames = core.tick(secs(3.2));
    assert_eq!(frames.len(), 5 + 1);
    assert_eq!(core.cuts().len(), 1);
    let cut = &core.cuts()[0];
    assert!(
        (cut.wall_start - 0.1).abs() < 1e-6 && (cut.wall_end - 3.1).abs() < 1e-6,
        "{cut:?}"
    );
    assert!((cut.kept - 0.5).abs() < 1e-6);
    assert_eq!(core.video_duration(), secs(0.7));

    // A run shorter than the threshold is kept whole.
    let frames = core.tick(secs(3.9));
    assert_eq!(frames.len(), 0);
    core.rect(secs(3.95), 0, 0, 100, 100, &solid(100, 100, GREEN));
    let frames = core.tick(secs(4.0));
    assert_eq!(
        frames.len(),
        7 + 1,
        "0.7 s of idle below the threshold is kept whole"
    );
    assert_eq!(core.cuts().len(), 1);

    // Finishing closes an open run too.
    let frames = core.finish(secs(6.0));
    assert_eq!(frames.len(), 5, "2 s idle at the end becomes 0.5 s");
    assert_eq!(core.cuts().len(), 2);
}

/// Timeline timestamps are in output-video time, so an input after a cut is
/// stamped where it appears in the video, not where it happened on the wall.
#[test]
fn the_timeline_maps_wall_time_through_cuts() {
    let size = Size::new(8, 8);
    let mut core = Core::new(settings(10, size, Some(1.0)));
    core.connected(secs(0.0), 8, 8);
    core.rect(secs(0.0), 0, 0, 8, 8, &solid(8, 8, RED));
    core.tick(secs(0.1));
    core.input(secs(0.15), InputEvent::Text);
    // Idle from 0.2 to 5.2, then a click at 5.25.
    core.tick(secs(5.2));
    core.input(
        secs(5.25),
        InputEvent::Click {
            button: "left".into(),
            x: Some(1),
            y: Some(1),
        },
    );
    core.finish(secs(5.3));
    let tl = core.timeline();
    assert_eq!(tl.len(), 2);
    let event = serde_json::to_value(&tl[0]).unwrap();
    assert_eq!(event["kind"], "text");
    assert!(event.get("text").is_none());
    assert!((tl[0].at - 0.15).abs() < 1e-6, "{:?}", tl[0]);
    assert!((tl[0].wall - 0.15).abs() < 1e-6);
    // Video: 0.2 s active, 5 s idle kept as 0.5 s, then 0.05 into the next.
    assert!((tl[1].at - 0.75).abs() < 1e-6, "{:?}", tl[1]);
    assert!((tl[1].wall - 5.25).abs() < 1e-6);
    assert_eq!(
        tl[1].event,
        InputEvent::Click {
            button: "left".into(),
            x: Some(1),
            y: Some(1)
        }
    );

    let json = serde_json::to_value(&tl[1]).unwrap();
    assert_eq!(json["kind"], "click");
    assert_eq!(json["x"], 1);
}

/// A recording stopped before its first interval ends still yields one
/// frame, so the file is a video.
#[test]
fn finishing_at_once_still_yields_a_frame() {
    let size = Size::new(8, 8);
    let mut core = Core::new(settings(10, size, None));
    core.connected(secs(0.0), 8, 8);
    core.rect(secs(0.01), 0, 0, 8, 8, &solid(8, 8, RED));
    let frames = core.finish(secs(0.02));
    assert_eq!(frames.len(), 1);
    assert!(all(&frames[0], RED));
    assert_eq!(core.video_duration(), secs(0.1));
}

/// Without compression nothing is ever cut and the timeline is wall time.
#[test]
fn without_compression_video_time_is_wall_time() {
    let size = Size::new(8, 8);
    let mut core = Core::new(settings(10, size, None));
    core.connected(secs(0.0), 8, 8);
    core.tick(secs(4.0));
    core.input(secs(4.05), InputEvent::Move { x: 0, y: 0 });
    assert_eq!(core.finish(secs(4.1)).len(), 1);
    assert!(core.cuts().is_empty());
    assert!((core.timeline()[0].at - 4.05).abs() < 1e-6);
    assert_eq!(core.video_duration(), secs(4.1));
}

/// Across a disconnect and reconnect the last picture holds, and the new
/// server's size is taken up when its pixels arrive.
#[test]
fn the_last_frame_holds_across_a_gap() {
    let size = Size::new(8, 8);
    let mut core = Core::new(settings(10, size, None));
    core.connected(secs(0.0), 8, 8);
    core.rect(secs(0.0), 0, 0, 8, 8, &solid(8, 8, RED));
    core.tick(secs(0.1));
    core.disconnected(secs(0.12));
    let frames = core.tick(secs(1.0));
    assert_eq!(frames.len(), 9);
    assert!(
        frames.iter().all(|f| all(f, RED)),
        "the gap shows the last picture"
    );
    core.connected(secs(1.05), 4, 4);
    let frame = core.tick(secs(1.1)).pop().unwrap();
    assert!(all(&frame, RED), "still held until the new screen paints");
    core.rect(secs(1.15), 0, 0, 4, 4, &solid(4, 4, GREEN));
    let frame = core.tick(secs(1.2)).pop().unwrap();
    assert!(all(&frame, GREEN));
}

/// A click with no coordinates ripples where the pointer last was, and a
/// drag ripples at both ends.
#[test]
fn clicks_without_a_point_and_drags_use_the_pointer() {
    let size = Size::new(64, 64);
    let mut core = Core::new(settings(10, size, None));
    core.connected(secs(0.0), 64, 64);
    core.rect(secs(0.0), 0, 0, 64, 64, &solid(64, 64, BLACK));
    core.input(
        secs(0.01),
        InputEvent::Click {
            button: "left".into(),
            x: None,
            y: None,
        },
    );
    let frame = core.tick(secs(0.1)).pop().unwrap();
    assert!(
        all(&frame, BLACK),
        "no pointer position known: nothing to ripple at"
    );

    core.input(secs(0.11), InputEvent::Move { x: 10, y: 10 });
    core.input(
        secs(0.12),
        InputEvent::Click {
            button: "right".into(),
            x: None,
            y: None,
        },
    );
    let frame = core.tick(secs(0.2)).pop().unwrap();
    assert_ne!(pixel(&frame, size, 10, 10), BLACK);

    core.input(
        secs(0.81),
        InputEvent::Drag {
            x1: 20,
            y1: 20,
            x2: 50,
            y2: 50,
        },
    );
    let frame = core.tick(secs(0.9)).pop().unwrap();
    assert_ne!(pixel(&frame, size, 20, 20), BLACK);
    assert_ne!(pixel(&frame, size, 50, 50), BLACK);
    assert_eq!(pixel(&frame, size, 35, 35), BLACK);
}

/// A 1x1 cursor of one premultiplied pixel, hotspot (0,0).
fn dot(rgba: [u8; 4], hotspot: (u16, u16)) -> CursorShape {
    CursorShape {
        hotspot,
        width: 1,
        height: 1,
        rgba: rgba.to_vec(),
    }
}

/// QEMU re-announces the last shape with its hotspot zeroed at a virtio-gpu
/// reset and beside every `DesktopSize` through a reboot. Such a rect hides
/// the pointer rather than re-arming it, and it stays hidden across the
/// mode changes that follow until the guest defines a shape of its own.
#[test]
fn a_stale_resend_of_the_known_shape_hides_the_pointer() {
    let size = Size::new(8, 8);
    let mut core = Core::new(settings(10, size, None));
    core.connected(secs(0.0), 8, 8);
    core.rect(secs(0.0), 0, 0, 8, 8, &solid(8, 8, BLACK));
    core.input(secs(0.01), InputEvent::Move { x: 4, y: 4 });
    core.rfb_cursor(secs(0.02), arrow());
    assert!(core.draws_pointer());

    // The reset: same pixels, hotspot (0,0), no DesktopSize with it.
    let mut stale = arrow();
    stale.hotspot = (0, 0);
    core.rfb_cursor(secs(0.5), stale.clone());
    assert!(!core.draws_pointer(), "the reset re-send hides the pointer");
    let frame = core.tick(secs(0.6)).pop().unwrap();
    assert!(all(&frame, BLACK));

    // Firmware text mode, then the kernel's mode: each DesktopSize carries
    // the stale shape again.
    core.desktop_size(secs(1.0), 4, 2);
    core.rfb_cursor(secs(1.0), stale.clone());
    assert!(!core.draws_pointer(), "stale with the firmware DesktopSize");
    core.desktop_size(secs(2.0), 8, 8);
    core.rfb_cursor(secs(2.0), stale);
    assert!(!core.draws_pointer(), "stale with the kernel DesktopSize");

    // The greeter defines its own cursor: a different shape, drawn again.
    let mut greeter = arrow();
    greeter.rgba[0] = 0;
    core.rfb_cursor(secs(3.0), greeter);
    assert!(core.draws_pointer(), "a genuinely new shape is drawn");
}

/// A running desktop that changes resolution sends a `DesktopSize` and then
/// defines its cursor again with the real hotspot. The same pixels with a
/// non-zero hotspot are the guest's own definition, so the pointer shows
/// again once it arrives.
#[test]
fn a_legitimate_redefinition_after_a_mode_change_shows_the_pointer() {
    let size = Size::new(8, 8);
    let mut core = Core::new(settings(10, size, None));
    core.connected(secs(0.0), 8, 8);
    core.rect(secs(0.0), 0, 0, 8, 8, &solid(8, 8, BLACK));
    core.input(secs(0.01), InputEvent::Move { x: 4, y: 4 });
    core.rfb_cursor(secs(0.02), arrow());

    core.desktop_size(secs(1.0), 4, 4);
    let mut stale = arrow();
    stale.hotspot = (0, 0);
    core.rfb_cursor(secs(1.0), stale);
    assert!(!core.draws_pointer(), "QEMU's re-send with the DesktopSize");
    core.rect(secs(1.1), 0, 0, 4, 4, &solid(4, 4, GREEN));
    core.rfb_cursor(secs(1.2), arrow());
    assert!(
        core.draws_pointer(),
        "the compositor's own redefinition carries its hotspot"
    );
    let frame = core.tick(secs(1.3)).pop().unwrap();
    assert_eq!(pixel(&frame, size, 6, 6), [255, 255, 255]);
}

/// A shape whose own hotspot is (0,0) cannot be told from QEMU's re-send of
/// it: the first definition is drawn, an identical repeat is treated as
/// stale and hides the pointer, and a different shape shows it again.
#[test]
fn rfb_treats_an_identical_repeat_with_a_zero_hotspot_as_stale() {
    let size = Size::new(8, 8);
    let mut core = Core::new(settings(10, size, None));
    core.connected(secs(0.0), 8, 8);
    core.input(secs(0.01), InputEvent::Move { x: 4, y: 4 });
    let zero = dot([255, 255, 255, 255], (0, 0));
    core.rfb_cursor(secs(0.02), zero.clone());
    assert!(core.draws_pointer(), "the first definition is genuine");
    core.rfb_cursor(secs(0.5), zero);
    assert!(!core.draws_pointer(), "an identical repeat is hidden");
    core.rfb_cursor(secs(1.0), dot([0, 0, 0, 255], (0, 0)));
    assert!(core.draws_pointer(), "a different shape is drawn");
}

#[test]
fn native_draws_an_identical_zero_hotspot_shape_after_a_move() {
    let size = Size::new(8, 8);
    let mut core = Core::new(settings(10, size, None));
    core.connected(secs(0.0), 8, 8);
    core.rect(secs(0.0), 0, 0, 8, 8, &solid(8, 8, BLACK));
    let mut shape = arrow();
    shape.hotspot = (0, 0);
    core.cursor(secs(0.01), shape.clone());
    core.pointer_state(secs(0.01), 1, 1, true);
    let frame = core.tick(secs(0.1)).pop().unwrap();
    assert_eq!(pixel(&frame, size, 1, 1), [255; 3]);

    core.cursor(secs(0.11), shape);
    core.pointer_state(secs(0.11), 4, 4, true);
    let frame = core.tick(secs(0.2)).pop().unwrap();
    assert_eq!(pixel(&frame, size, 4, 4), [255; 3]);
    assert_eq!(pixel(&frame, size, 1, 1), BLACK);
}

/// Alpha cursor pixels arrive premultiplied, so they are added to what is
/// left of the pixel beneath, not blended as straight alpha. The figures are
/// the ones measured live: ComixCursors-Blue's most opaque pixel reaches the
/// recorder as (78,162,179) at alpha 190.
#[test]
fn alpha_cursor_pixels_blend_as_premultiplied() {
    let size = Size::new(4, 4);
    let bg = [40, 120, 60];
    let mut core = Core::new(settings(10, size, None));
    core.connected(secs(0.0), 4, 4);
    core.rect(secs(0.0), 0, 0, 4, 4, &solid(4, 4, bg));
    core.input(secs(0.01), InputEvent::Move { x: 2, y: 2 });
    core.cursor(secs(0.02), dot([78, 162, 179, 190], (0, 0)));
    let frame = core.tick(secs(0.1)).pop().unwrap();
    let got = pixel(&frame, size, 2, 2);
    // src + dst * (1 - 190/255) = (88.2, 192.6, 194.3)
    let premultiplied: [i32; 3] = [88, 193, 194];
    // src * a + dst * (1 - a) would give (68, 151, 149): too dark.
    let straight: [i32; 3] = [68, 151, 149];
    for c in 0..3 {
        assert!(
            (i32::from(got[c]) - premultiplied[c]).abs() <= 1,
            "channel {c}: got {got:?}, want {premultiplied:?}"
        );
        assert!((i32::from(got[c]) - straight[c]).abs() > 10);
    }
    assert_eq!(pixel(&frame, size, 1, 1), bg, "neighbour untouched");
}

/// A fully opaque pixel replaces the background and a fully transparent one
/// leaves it, under either reading of alpha, which is what a RichCursor's
/// 1-bit mask relies on.
#[test]
fn opaque_and_transparent_cursor_pixels_are_exact() {
    let size = Size::new(4, 4);
    let mut core = Core::new(settings(10, size, None));
    core.connected(secs(0.0), 4, 4);
    core.rect(secs(0.0), 0, 0, 4, 4, &solid(4, 4, GREEN));
    core.input(secs(0.01), InputEvent::Move { x: 1, y: 1 });
    core.cursor(secs(0.02), dot([200, 10, 30, 255], (0, 0)));
    let frame = core.tick(secs(0.1)).pop().unwrap();
    assert_eq!(pixel(&frame, size, 1, 1), [200, 10, 30]);
    core.cursor(secs(0.11), dot([200, 10, 30, 0], (0, 0)));
    let frame = core.tick(secs(0.2)).pop().unwrap();
    assert_eq!(pixel(&frame, size, 1, 1), GREEN);
}

/// The pointer is drawn above the ripple: a click under an opaque cursor
/// leaves the cursor's own pixels untinted while the ripple shows around it.
#[test]
fn the_pointer_sits_above_the_ripple() {
    let size = Size::new(64, 64);
    let mut core = Core::new(settings(10, size, None));
    core.connected(secs(0.0), 64, 64);
    core.rect(secs(0.0), 0, 0, 64, 64, &solid(64, 64, BLACK));
    core.cursor(secs(0.01), arrow());
    core.input(
        secs(0.05),
        InputEvent::Click {
            button: "left".into(),
            x: Some(32),
            y: Some(32),
        },
    );
    let frame = core.tick(secs(0.1)).pop().unwrap();
    assert_eq!(
        pixel(&frame, size, 31, 31),
        [255, 255, 255],
        "the cursor's opaque pixel is not tinted by the ripple"
    );
    assert_eq!(pixel(&frame, size, 32, 31), [255, 255, 255]);
    let beside = pixel(&frame, size, 36, 32);
    assert!(
        beside[0] > 90 && beside[2] == 0,
        "the ripple is there around it: {beside:?}"
    );
}

/// A display that reports the guest's own pointer (vmlab-hv's native
/// protocol) moves and hides it, and a move alone keeps the interval
/// active.
#[test]
fn the_guests_reported_pointer_moves_and_hides_it() {
    let size = Size::new(8, 8);
    let mut core = Core::new(settings(10, size, Some(0.5)));
    core.connected(secs(0.0), 8, 8);
    core.rect(secs(0.0), 0, 0, 8, 8, &solid(8, 8, BLACK));
    core.cursor(secs(0.01), arrow());
    core.pointer_state(secs(0.02), 4, 4, true);
    let frame = core.tick(secs(0.1)).pop().unwrap();
    assert_eq!(pixel(&frame, size, 3, 3), [255, 255, 255]);

    core.pointer_state(secs(0.11), 1, 1, true);
    let frame = core.tick(secs(0.2)).pop().expect("a move is activity");
    assert_eq!(pixel(&frame, size, 0, 0), [255, 255, 255]);
    assert_eq!(pixel(&frame, size, 3, 3), BLACK);

    core.pointer_state(secs(0.21), 1, 1, false);
    let frame = core.tick(secs(0.3)).pop().expect("hiding is activity");
    assert!(all(&frame, BLACK), "a hidden pointer is not drawn");
}

/// A display may repaint far more than it changes — vmlab-hv's native
/// protocol reports a whole-screen flush for every caret blink. Only the
/// pixels that change count, so the stretch is still idle and cut.
#[test]
fn a_whole_screen_repaint_that_changes_a_caret_is_idle() {
    let size = Size::new(8, 8);
    let mut core = Core::new(settings(10, size, Some(1.0)));
    core.connected(secs(0.0), 100, 100);
    let mut screen = solid(100, 100, RED);
    core.rect(secs(0.0), 0, 0, 100, 100, &screen);
    assert_eq!(
        core.tick(secs(0.1)).len(),
        1,
        "the first picture is activity"
    );

    // 3 s of whole-screen repaints, each toggling an 8x16 caret.
    for i in 1..=30 {
        let colour = if i % 2 == 0 { RED } else { GREEN };
        for row in 0..16 {
            for col in 0..8 {
                let p = (row * 100 + col) * 4;
                screen[p..p + 3].copy_from_slice(&[colour[2], colour[1], colour[0]]);
            }
        }
        core.rect(secs(0.1 * f64::from(i) + 0.05), 0, 0, 100, 100, &screen);
    }
    assert_eq!(
        core.tick(secs(3.1)).len(),
        0,
        "an open idle run emits nothing yet"
    );
    let frames = core.finish(secs(3.1));
    assert_eq!(frames.len(), 5, "3 s of caret blinks becomes 0.5 s");
    assert_eq!(core.cuts().len(), 1);
}

/// A clock that comes back late owes many intervals. They show one picture,
/// so the batch must not hold one copy for each (review record-vision F2,
/// part 1).
#[test]
fn a_late_tick_does_not_return_an_unbounded_batch() {
    let size = Size::new(16, 16);
    let mut core = Core::new(settings(30, size, None));
    core.connected(secs(0.0), 16, 16);
    core.rect(secs(0.0), 0, 0, 16, 16, &solid(16, 16, RED));
    let frames = core.tick(secs(600.0));
    assert!(
        frames.held() <= core.queue_limit(),
        "the batch holds {} frames",
        frames.held()
    );
    assert_eq!(frames.len(), 18_000, "no output time is lost");
    assert_eq!(core.dropped_frames(), 0, "one picture, nothing to drop");
}

/// Display events advance the clock too. With nobody taking the frames, a
/// guest that paints in every interval must not grow the queue past its
/// limit (F2, part 2).
#[test]
fn events_do_not_pile_frames_while_nobody_ticks() {
    let size = Size::new(16, 16);
    let mut core = Core::new(settings(30, size, None));
    core.connected(secs(0.0), 16, 16);
    for i in 0..=18_000u32 {
        // A new colour in every interval, so no two frames are equal.
        let colour = [i as u8, (i >> 8) as u8, 7];
        core.rect(
            Duration::from_nanos(u64::from(i) * 1_000_000_000 / 30),
            0,
            0,
            16,
            16,
            &solid(16, 16, colour),
        );
    }
    let frames = core.tick(secs(600.0));
    assert!(
        frames.held() <= core.queue_limit(),
        "the queue holds {} frames",
        frames.held()
    );
    assert_eq!(frames.len(), 18_000, "no output time is lost");
    assert_eq!(
        core.dropped_frames(),
        18_000 - core.queue_limit() as u64,
        "what did not fit repeats the newest queued picture"
    );
    assert_eq!(core.tick(secs(600.0)).len(), 0, "the queue was taken");
}

/// An idle run that ends below the threshold is written out whole. It is one
/// picture, so it must not become one copy for each interval (F2, part 3).
#[test]
fn a_long_idle_run_below_the_threshold_is_not_cloned() {
    let size = Size::new(16, 16);
    let mut core = Core::new(settings(30, size, Some(600.0)));
    core.connected(secs(0.0), 16, 16);
    core.rect(secs(0.0), 0, 0, 16, 16, &solid(16, 16, RED));
    core.input(
        secs(599.0),
        InputEvent::Keys {
            chord: "ret".into(),
        },
    );
    let frames = core.tick(secs(599.1));
    assert!(
        frames.held() <= core.queue_limit(),
        "the batch holds {} frames",
        frames.held()
    );
    assert!(core.cuts().is_empty(), "the run is below the threshold");
    assert_eq!(frames.len(), 17_971, "no output time is lost");
    assert_eq!(core.dropped_frames(), 0, "one picture, nothing to drop");
}

/// The intervals of all spans, after the core has gone on to `now`.
fn shown(core: &mut Core, now: f64) -> Vec<(u64, u64)> {
    let spans = core.take_spans(secs(now));
    spans.iter().map(|s| (s.from, s.to)).collect()
}

#[test]
fn a_stretch_with_sound_is_not_idle() {
    let size = Size::new(32, 32);
    let mut core = Core::new(settings(10, size, Some(1.0)));
    core.connected(Duration::ZERO, 32, 32);
    // A still picture for 10 s, with sound from 3.0 to 6.0 s that is told as
    // it plays.
    for i in 0..30 {
        let at = 3.0 + f64::from(i) * 0.1;
        core.tick(secs(at));
        core.sound(secs(at), secs(at + 0.09));
    }
    core.finish(secs(10.0));
    // The last half second of the first stretch, the sound, and the last
    // half second of the other.
    assert_eq!(shown(&mut core, 10.0), [(25, 60), (95, 100)]);
    assert_eq!(core.video_duration(), secs(4.0));
    assert_eq!(core.cuts().len(), 2);
    assert_eq!(
        (core.cuts()[0].wall_start, core.cuts()[0].wall_end),
        (0.0, 3.0)
    );
    assert_eq!(
        (core.cuts()[1].wall_start, core.cuts()[1].wall_end),
        (6.0, 10.0)
    );
}

#[test]
fn a_sound_told_late_is_taken_out_of_the_open_idle_run() {
    let size = Size::new(32, 32);
    let mut core = Core::new(settings(10, size, Some(1.0)));
    core.connected(Duration::ZERO, 32, 32);
    assert!(core.tick(secs(4.0)).is_empty());
    // It played from 3.0 to 3.2 s.
    core.sound(secs(3.0), secs(3.15));
    assert_eq!(shown(&mut core, 4.0), [(25, 32)]);
    assert_eq!(core.tick(secs(4.0)).len(), 7);
    // The stretch after it is idle again, and is cut from its start.
    core.finish(secs(8.0));
    assert_eq!(shown(&mut core, 8.0), [(75, 80)]);
    assert_eq!(core.cuts()[1].wall_start, 3.2);
}

/// The picture ends the idle run first, and the sound of the same moment
/// comes after it: what the cut keeps is the end of the run.
#[test]
fn the_end_of_an_idle_run_is_what_stays_of_it() {
    let size = Size::new(128, 128);
    let mut core = Core::new(settings(10, size, Some(1.0)));
    core.connected(Duration::ZERO, 128, 128);
    core.rect(secs(5.01), 0, 0, 128, 128, &solid(128, 128, [255, 0, 0]));
    let frames = core.tick(secs(5.1));
    core.sound(secs(4.95), secs(5.05));
    core.finish(secs(5.5));
    assert_eq!(shown(&mut core, 9.0), [(45, 55)]);
    // The new picture is not in the stretch before it.
    assert!(all(&frames[4], [0; 3]) && all(&frames[5], [255, 0, 0]));
}

#[test]
fn sound_changes_nothing_without_compression() {
    let size = Size::new(32, 32);
    let mut core = Core::new(settings(10, size, None));
    core.connected(Duration::ZERO, 32, 32);
    core.sound(secs(0.5), secs(0.6));
    assert_eq!(core.finish(secs(1.0)).len(), 10);
    assert_eq!(shown(&mut core, 5.0), [(0, 10)]);
}
