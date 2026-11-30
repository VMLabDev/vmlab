//! The agent's slot writer (`guest/agent/src/appwin/region.rs`, AC5) against
//! vmlab-hv's own reader of the window device (`vdisplay_windows.rs`, AC1):
//! the two halves of CONTRACT.md agree on every frame, size change, move,
//! free and reset.

#[allow(dead_code)]
#[path = "../../../../guest/agent/src/appwin/region.rs"]
mod region;

use region::{Geometry, Memory, Published, VISIBLE, Writer};
use vmlab_hv_devices::Resettable;
use vmlab_hv_devices::vdisplay::Device;
use vmlab_hv_devices::vdisplay_windows::{WindowEvent, WindowFrame, WindowReader};

const SIZE: u64 = 256 << 20;

fn device(slots: u32) -> (Device, WindowReader, Writer) {
    let device = Device::new_windows(SIZE, slots).expect("window device");
    let reader = WindowReader::new(device.region.clone()).expect("reader");
    let region = &device.region;
    // SAFETY: the region's mapping is page aligned and lives as long as the
    // device, which every test keeps beside the writer.
    let memory = unsafe { Memory::new(region.host_address() as *mut u8, region.size()) };
    let writer = Writer::start(memory).expect("a valid version-2 header");
    (device, reader, writer)
}

/// Every pixel of a frame of `width` by `height`: its row, its column and `n`.
fn picture(width: u32, height: u32, n: u8) -> Vec<u8> {
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            pixels.extend_from_slice(&[x as u8, y as u8, n, 0]);
        }
    }
    pixels
}

fn frames(events: Vec<WindowEvent>) -> Vec<WindowFrame> {
    events
        .into_iter()
        .map(|e| match e {
            WindowEvent::Frame(f) => f,
            other => panic!("expected only frames, got {other:?}"),
        })
        .collect()
}

#[test]
fn the_host_reads_every_window_that_the_agent_writes() {
    let (_device, mut reader, mut writer) = device(32);
    assert_eq!(writer.layout().slots, 32);
    let at = |x, y| Geometry {
        x,
        y,
        flags: VISIBLE,
        parent: 0,
        dpi: 96,
    };
    let a = writer.claim(320, 200, at(10, 20)).unwrap();
    let b = writer.claim(64, 48, at(-8, 400)).unwrap();
    assert!(
        reader.poll().unwrap().is_empty(),
        "no frame before a publication"
    );
    let pa = picture(320, 200, 1);
    let pb = picture(64, 48, 2);
    writer.publish(&a, &pa, Some((0, 199))).unwrap();
    writer.publish(&b, &pb, Some((0, 47))).unwrap();
    let got = frames(reader.poll().unwrap());
    assert_eq!(got.len(), 2);
    let fa = got.iter().find(|f| f.window == a.id()).unwrap();
    let fb = got.iter().find(|f| f.window == b.id()).unwrap();
    assert_eq!(
        (fa.width, fa.height, fa.stride, fa.x, fa.y),
        (320, 200, 1280, 10, 20)
    );
    assert_eq!(fa.pixels, pa);
    assert_eq!(
        (fb.width, fb.height, fb.x, fb.y, fb.dpi),
        (64, 48, -8, 400, 96)
    );
    assert_eq!(fb.pixels, pb);

    // A change of rows 50 to 59 of window a: the damage says so, and the
    // host's copy of the whole front buffer is the whole new picture.
    let mut pa2 = pa.clone();
    for byte in &mut pa2[50 * 1280..60 * 1280] {
        *byte ^= 0xff;
    }
    let published = writer.publish(&a, &pa2, Some((50, 59))).unwrap();
    assert!(matches!(published, Published::Frame { seq: 2, .. }));
    let got = frames(reader.poll().unwrap());
    assert_eq!(got.len(), 1);
    assert_eq!(
        (got[0].damage.y, got[0].damage.height, got[0].damage.width),
        (50, 10, 320)
    );
    assert_eq!(got[0].pixels, pa2);

    // A larger window a: new extents, and the host follows the size.
    writer.resize(&a, 1920, 1080).unwrap();
    let big = picture(1920, 1080, 3);
    writer.publish(&a, &big, Some((0, 1079))).unwrap();
    let got = frames(reader.poll().unwrap());
    assert_eq!((got[0].width, got[0].height), (1920, 1080));
    assert_eq!(got[0].pixels, big);
    writer.publish(&a, &big, None).unwrap();
    let got = frames(reader.poll().unwrap());
    assert_eq!(
        got[0].pixels, big,
        "the other buffer got the whole frame too"
    );
    assert_eq!(
        writer.publish(&a, &big, None).unwrap(),
        Published::Unchanged
    );
    assert!(reader.poll().unwrap().is_empty());

    // A move without a frame, then a free.
    assert!(writer.set_geometry(&b, at(5, 6)));
    assert_eq!(
        reader.poll().unwrap(),
        vec![WindowEvent::Moved {
            window: b.id(),
            x: 5,
            y: 6
        }]
    );
    let id = b.id();
    writer.free(b);
    assert_eq!(reader.poll().unwrap(), vec![WindowEvent::Gone(id)]);
    assert!(reader.refused().is_empty(), "{:?}", reader.refused());
    assert_eq!(reader.retries(), 0);
}

#[test]
fn after_a_reset_the_agent_publishes_every_window_again_under_its_id() {
    let (mut device, mut reader, mut writer) = device(4);
    let a = writer.claim(100, 60, Geometry::default()).unwrap();
    let pa = picture(100, 60, 7);
    writer.publish(&a, &pa, Some((0, 59))).unwrap();
    assert_eq!(frames(reader.poll().unwrap()).len(), 1);
    device.reset().unwrap();
    assert_eq!(reader.poll().unwrap(), vec![WindowEvent::Gone(a.id())]);
    assert!(writer.host_epoch_moved());
    assert!(writer.reclaim().is_empty());
    // The picture did not change, and it is published again in full.
    writer.publish(&a, &pa, None).unwrap();
    let got = frames(reader.poll().unwrap());
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].window, a.id());
    assert_eq!(got[0].pixels, pa);
    assert!(reader.refused().is_empty(), "{:?}", reader.refused());
}

/// U10: the desktop of several guest monitors that the agent writes is the
/// desktop the host reads, a reset empties it, and the agent's reclaim after
/// the reset writes it again.
#[test]
fn the_host_reads_the_guest_desktop_that_the_agent_writes() {
    let (mut device, mut reader, mut writer) = device(2);
    assert_eq!(reader.desktop(), None, "no desktop before the helper's");
    // A 1920x1080 primary monitor and a 1280x1024 one left of it.
    let two = region::Desktop {
        x: -1280,
        y: 0,
        width: 3200,
        height: 1080,
    };
    assert!(writer.set_desktop(two));
    assert!(!writer.set_desktop(two), "the same desktop changes nothing");
    let read = |d: region::Desktop| vmlab_hv_display::Desktop {
        x: d.x,
        y: d.y,
        width: d.width,
        height: d.height,
    };
    assert_eq!(reader.desktop(), Some(read(two)));
    let one = region::Desktop {
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
    };
    assert!(writer.set_desktop(one));
    assert_eq!(reader.desktop(), Some(read(one)));
    device.reset().unwrap();
    assert_eq!(reader.desktop(), None, "a reset empties the header");
    assert!(writer.host_epoch_moved());
    assert!(writer.reclaim().is_empty());
    assert_eq!(reader.desktop(), Some(read(one)), "written again");
}
