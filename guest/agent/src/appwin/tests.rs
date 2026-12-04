//! Unit tests of the slot writer, the heap, the row compare, the pipe lines
//! and the window tracker, on the host.

use std::time::{Duration, Instant};

use super::lines::{Changed, FromHelper, Opened, ToHelper};
use super::region::*;
use super::tracker::{Change, NO_WINDOW_AFTER, Seen, Tracker};

#[test]
fn capture_retry_needs_both_the_time_and_the_tries() {
    use super::{CAPTURE_RETRY_FOR, CAPTURE_RETRY_TRIES, CaptureRetry, capture_retry};
    let first = Instant::now();
    let mut retry = capture_retry(None, first);
    assert_eq!(retry, Some(CaptureRetry { first, tries: 1 }));
    // Many tries in a short time: still retried.
    for _ in 1..CAPTURE_RETRY_TRIES * 2 {
        retry = capture_retry(retry, first + Duration::from_millis(500));
        assert!(retry.is_some());
    }
    // A guest that stalled past the time with few tries: still retried.
    let stalled = capture_retry(
        Some(CaptureRetry { first, tries: 2 }),
        first + CAPTURE_RETRY_FOR * 4,
    );
    assert_eq!(stalled, Some(CaptureRetry { first, tries: 3 }));
    // Both the time and the tries: refused for good.
    let last = Some(CaptureRetry {
        first,
        tries: CAPTURE_RETRY_TRIES - 1,
    });
    assert_eq!(capture_retry(last, first + CAPTURE_RETRY_FOR), None);
    assert!(capture_retry(last, first + CAPTURE_RETRY_FOR - Duration::from_millis(1)).is_some());
}

const TABLE: u64 = 0x41000;

/// A region in the test's own memory with the header the host writes
/// (CONTRACT.md): `slots` slots and `heap_pages` pages of heap.
struct TestRegion {
    words: Vec<u64>,
    slots: u32,
}

impl TestRegion {
    fn new(slots: u32, heap_pages: u64) -> Self {
        let heap = align_page(TABLE + slots as u64 * SLOT_SIZE);
        let size = heap + heap_pages * PAGE;
        let mut region = Self {
            words: vec![0; (size / 8) as usize],
            slots,
        };
        let m = region.memory();
        m.copy_in(0, MAGIC);
        m.w32(H_VERSION, VERSION);
        m.w32(H_HEADER_SIZE, HEADER_SIZE as u32);
        m.w64(H_REGION_SIZE, size);
        m.w32(H_MAX_WIDTH, 64);
        m.w32(H_MAX_HEIGHT, 32);
        m.w32(H_FEATURES, FEATURE_WINDOWS);
        m.w32(H_SLOT_COUNT, slots);
        m.w64(H_TABLE, TABLE);
        m.w64(H_HEAP, heap);
        m.w64(H_HEAP_SIZE, size - heap);
        m.w32(H_HOST_EPOCH, 1);
        region
    }

    /// A second view of the same memory, as the host has.
    fn memory(&mut self) -> Memory {
        let size = self.words.len() as u64 * 8;
        // SAFETY: the vector is 8-aligned, outlives every view in a test,
        // and is never reallocated.
        unsafe { Memory::new(self.words.as_mut_ptr() as *mut u8, size) }
    }

    fn heap(&self) -> u64 {
        align_page(TABLE + self.slots as u64 * SLOT_SIZE)
    }

    /// What the host does on a reset: an empty table and the next epoch.
    fn host_reset(&mut self) {
        let m = self.memory();
        for offset in (TABLE..TABLE + self.slots as u64 * SLOT_SIZE).step_by(4) {
            m.w32(offset, 0);
        }
        m.w32(H_HOST_EPOCH, m.r32(H_HOST_EPOCH) + 1);
    }
}

/// A frame whose every pixel is `value` plus its row.
fn frame(width: u32, height: u32, value: u8) -> Vec<u8> {
    let mut pixels = Vec::new();
    for y in 0..height {
        for _ in 0..width {
            pixels.extend_from_slice(&[value.wrapping_add(y as u8), 1, 2, 0]);
        }
    }
    pixels
}

/// The host's view of a slot's front buffer, as the reader copies it.
fn front(m: &Memory, slot: u32) -> (u32, u32, u32, Vec<u8>) {
    let base = TABLE + slot as u64 * SLOT_SIZE;
    let front = m.r32(base + S_FRONT);
    let (width, height, stride) = (
        m.r32(base + S_WIDTH),
        m.r32(base + S_HEIGHT),
        m.r32(base + S_STRIDE),
    );
    let field = if front == 0 { S_BUF0 } else { S_BUF1 };
    let offset = m.r64(base + field);
    let mut pixels = Vec::new();
    for i in 0..(stride as u64 * height as u64) {
        let word = m.r64((offset + i) & !7);
        pixels.push((word >> (((offset + i) & 7) * 8)) as u8);
    }
    (width, height, m.r32(base + S_SEQ), pixels)
}

fn start(region: &mut TestRegion) -> Writer {
    Writer::start(region.memory()).expect("a valid header")
}

#[test]
fn the_header_is_checked_before_anything_is_written() {
    let mut region = TestRegion::new(4, 64);
    let m = region.memory();
    m.w32(H_VERSION, 1);
    assert!(
        Writer::start(region.memory())
            .unwrap_err()
            .contains("version 1")
    );
    m.w32(H_VERSION, 2);
    m.w32(H_FEATURES, 0);
    assert!(
        Writer::start(region.memory())
            .unwrap_err()
            .contains("windows feature")
    );
    m.w32(H_FEATURES, FEATURE_WINDOWS);
    m.w64(H_HEAP_SIZE, m.size());
    assert!(
        Writer::start(region.memory())
            .unwrap_err()
            .contains("do not fit")
    );
    m.w64(H_HEAP_SIZE, m.size() - region.heap());
    m.w64(H_TABLE, region.heap());
    assert!(
        Writer::start(region.memory())
            .unwrap_err()
            .contains("do not fit")
    );
    m.w64(H_TABLE, TABLE);
    m.copy_in(0, b"VMLABDSQ");
    assert!(
        Writer::start(region.memory())
            .unwrap_err()
            .contains("no VMLABDSP")
    );
    m.copy_in(0, MAGIC);
    assert_eq!(m.r32(G_HELPER_EPOCH), 0, "nothing written while refused");
    let writer = start(&mut region);
    assert_eq!(writer.layout().slots, 4);
    assert_eq!((m.r32(G_HELPER_EPOCH), m.r32(G_ACTIVE)), (1, 1));
}

#[test]
fn a_claim_and_a_publication_follow_the_contract() {
    let mut region = TestRegion::new(4, 64);
    let m = region.memory();
    let mut writer = start(&mut region);
    let table_seq = m.r32(G_TABLE_SEQ);
    let geometry = Geometry {
        x: -5,
        y: 7,
        flags: VISIBLE | FOCUSED,
        parent: 0,
        dpi: 96,
    };
    let window = writer.claim(16, 8, geometry).unwrap();
    assert_eq!(window.id() >> 32, 1, "the helper epoch in the high half");
    assert_ne!(window.id() as u32, 0);
    let base = TABLE + window.slot() as u64 * SLOT_SIZE;
    assert_eq!(m.r32(base + S_STATE), STATE_LIVE);
    assert_eq!(m.r64(base + S_WINDOW), window.id());
    assert_eq!(
        m.r32(base + S_SEQ),
        0,
        "no frame before the first publication"
    );
    assert_eq!(m.r32(G_TABLE_SEQ), table_seq + 1);
    assert_eq!(m.r32(base + S_X) as i32, -5);
    assert_eq!(m.r32(base + S_FLAGS), VISIBLE | FOCUSED);
    for field in [S_BUF0, S_BUF1] {
        let (offset, length) = (m.r64(base + field), m.r64(base + field + 8));
        assert!(offset.is_multiple_of(PAGE) && offset >= region.heap());
        assert!(length >= 16 * 4 * 8);
    }
    let pixels = frame(16, 8, 10);
    assert_eq!(
        writer.publish(&window, &pixels, Some((0, 7))).unwrap(),
        Published::Frame {
            seq: 1,
            rows: (0, 7)
        }
    );
    let (width, height, seq, read) = front(&m, window.slot());
    assert_eq!((width, height, seq), (16, 8, 1));
    assert_eq!(read, pixels);
    assert_eq!(m.r32(base + S_STRIDE), 64);
    assert_eq!(m.r32(base + S_FORMAT), XRGB8888);
    assert_eq!(m.r32(base + S_FRONT), 1, "the first frame goes to buffer 1");
}

#[test]
fn each_buffer_gets_the_rows_it_has_not_seen() {
    let mut region = TestRegion::new(2, 64);
    let m = region.memory();
    let mut writer = start(&mut region);
    let window = writer.claim(8, 6, Geometry::default()).unwrap();
    let base = TABLE + window.slot() as u64 * SLOT_SIZE;
    let mut pixels = frame(8, 6, 0);
    writer.publish(&window, &pixels, Some((0, 5))).unwrap();
    // Rows 2 and 3 change: buffer 0 still owes the whole first frame.
    pixels[2 * 32..4 * 32].fill(0xaa);
    let published = writer.publish(&window, &pixels, Some((2, 3))).unwrap();
    assert_eq!(
        published,
        Published::Frame {
            seq: 2,
            rows: (0, 5)
        }
    );
    assert_eq!(
        [0, 4, 8, 12].map(|o| m.r32(base + S_DAMAGE + o)),
        [0, 2, 8, 2]
    );
    assert_eq!(front(&m, window.slot()).3, pixels);
    // Row 5 changes: buffer 1 owes rows 2..=3 and now 5.
    pixels[5 * 32..6 * 32].fill(0x55);
    let published = writer.publish(&window, &pixels, Some((5, 5))).unwrap();
    assert_eq!(
        published,
        Published::Frame {
            seq: 3,
            rows: (2, 5)
        }
    );
    assert_eq!(front(&m, window.slot()).3, pixels);
    // Nothing changes: buffer 0 owes row 5 only, and gets it.
    let published = writer.publish(&window, &pixels, None).unwrap();
    assert_eq!(
        published,
        Published::Frame {
            seq: 4,
            rows: (5, 5)
        }
    );
    assert_eq!(front(&m, window.slot()).3, pixels);
    // Both buffers are current: an unchanged frame is not published.
    assert_eq!(
        writer.publish(&window, &pixels, None).unwrap(),
        Published::Unchanged
    );
    assert_eq!(m.r32(base + S_SEQ), 4);
}

#[test]
fn a_new_size_reallocates_the_back_buffer_and_keeps_the_front() {
    let mut region = TestRegion::new(2, 64);
    let m = region.memory();
    let mut writer = start(&mut region);
    let window = writer.claim(8, 4, Geometry::default()).unwrap();
    let base = TABLE + window.slot() as u64 * SLOT_SIZE;
    writer
        .publish(&window, &frame(8, 4, 1), Some((0, 3)))
        .unwrap();
    let front_extent = (m.r64(base + S_BUF1), m.r64(base + S_BUF1 + 8));
    // 64x32 needs two pages a buffer; the 8x4 extents have one.
    writer.resize(&window, 64, 32).unwrap();
    let big = frame(64, 32, 3);
    writer.publish(&window, &big, None).unwrap();
    assert_eq!(m.r32(base + S_FRONT), 0);
    assert_eq!(
        (m.r64(base + S_BUF1), m.r64(base + S_BUF1 + 8)),
        front_extent,
        "the old front keeps its extent until it is written again"
    );
    assert!(m.r64(base + S_BUF0 + 8) >= 64 * 4 * 32);
    assert_eq!(front(&m, window.slot()), (64, 32, 2, big.clone()));
    writer.publish(&window, &big, None).unwrap();
    assert!(m.r64(base + S_BUF1 + 8) >= 64 * 4 * 32);
    assert_eq!(front(&m, window.slot()).3, big);
    // Free gives every page back.
    writer.free(window);
    assert_eq!(writer.heap().available(), 64 * PAGE);
    assert_eq!(m.r32(base + S_STATE), STATE_FREE);
}

/// F5: a claim of a used slot leaves the last window's fields and frame
/// sequence in it, so the publishing sequence runs one ahead until the new
/// window's first frame, and a publication leaves the two equal.
#[test]
fn the_publishing_sequence_runs_ahead_until_a_frame_of_the_window_is_whole() {
    let mut region = TestRegion::new(1, 64);
    let m = region.memory();
    let mut writer = start(&mut region);
    let window = writer.claim(64, 32, Geometry::default()).unwrap();
    let base = TABLE + window.slot() as u64 * SLOT_SIZE;
    assert_eq!((m.r32(base + S_SEQ), m.r32(base + S_PUBLISHING)), (0, 1));
    for (seq, value) in [(1, 1), (2, 2)] {
        writer
            .publish(&window, &frame(64, 32, value), Some((0, 31)))
            .unwrap();
        assert_eq!(
            (m.r32(base + S_SEQ), m.r32(base + S_PUBLISHING)),
            (seq, seq)
        );
    }
    let slot = window.slot();
    writer.free(window);
    let small = writer.claim(8, 4, Geometry::default()).unwrap();
    assert_eq!(small.slot(), slot);
    assert_eq!(
        (
            m.r32(base + S_SEQ),
            m.r32(base + S_WIDTH),
            m.r32(base + S_PUBLISHING)
        ),
        (2, 64, 3),
        "the old window's frame is still in the slot, and named as no frame of this one"
    );
    writer
        .publish(&small, &frame(8, 4, 9), Some((0, 3)))
        .unwrap();
    assert_eq!((m.r32(base + S_SEQ), m.r32(base + S_PUBLISHING)), (3, 3));
    assert_eq!(front(&m, small.slot()), (8, 4, 3, frame(8, 4, 9)));
}

#[test]
fn windows_that_do_not_fit_are_refused_by_reason() {
    // 3 slots; 4 pages of heap hold two windows of one page a buffer.
    let mut region = TestRegion::new(3, 4);
    let mut writer = start(&mut region);
    assert_eq!(
        writer.claim(65, 1, Geometry::default()).unwrap_err(),
        Refusal::TooLarge
    );
    assert_eq!(
        writer.claim(1, 0, Geometry::default()).unwrap_err(),
        Refusal::TooLarge
    );
    let a = writer.claim(32, 32, Geometry::default()).unwrap();
    let b = writer.claim(32, 32, Geometry::default()).unwrap();
    assert_eq!(
        writer.claim(32, 32, Geometry::default()).unwrap_err(),
        Refusal::HeapFull
    );
    assert_eq!(writer.heap().available(), 0, "a failed claim keeps nothing");
    writer.free(a);
    let c = writer.claim(1, 1, Geometry::default()).unwrap();
    assert_eq!(
        writer.claim(1, 1, Geometry::default()).unwrap_err(),
        Refusal::HeapFull
    );
    assert_ne!(c.id(), b.id());
    // A window that grows past the heap loses its buffers by reason.
    writer.resize(&b, 64, 32).unwrap();
    assert_eq!(
        writer.publish(&b, &frame(64, 32, 0), None).unwrap_err(),
        Refusal::HeapFull
    );
    writer.free(b);
    writer.free(c);
    assert_eq!(writer.heap().available(), 4 * PAGE);
    let mut region = TestRegion::new(1, 16);
    let mut writer = start(&mut region);
    writer.claim(1, 1, Geometry::default()).unwrap();
    assert_eq!(
        writer.claim(1, 1, Geometry::default()).unwrap_err(),
        Refusal::TableFull
    );
}

#[test]
fn geometry_without_a_frame_moves_the_geometry_sequence() {
    let mut region = TestRegion::new(2, 16);
    let m = region.memory();
    let mut writer = start(&mut region);
    let window = writer.claim(4, 4, Geometry::default()).unwrap();
    let base = TABLE + window.slot() as u64 * SLOT_SIZE;
    let moved = Geometry {
        x: 100,
        y: -20,
        flags: VISIBLE | SUSPENDED,
        parent: 0,
        dpi: 120,
    };
    assert!(writer.set_geometry(&window, moved));
    assert!(
        !writer.set_geometry(&window, moved),
        "no change, no sequence"
    );
    assert_eq!(m.r32(base + S_GEOMETRY_SEQ), 1);
    assert_eq!(m.r32(base + S_Y) as i32, -20);
    assert_eq!(m.r32(base + S_FLAGS), VISIBLE | SUSPENDED);
    assert_eq!(m.r32(base + S_DPI), 120);
    assert_eq!(m.r32(base + S_SEQ), 0);
}

#[test]
fn a_host_epoch_reclaims_every_window_in_its_slot_owing_a_full_frame() {
    let mut region = TestRegion::new(4, 64);
    let m = region.memory();
    let mut writer = start(&mut region);
    let a = writer.claim(8, 4, Geometry::default()).unwrap();
    let b = writer.claim(8, 4, Geometry::default()).unwrap();
    let c = writer.claim(8, 4, Geometry::default()).unwrap();
    writer.free(b);
    let pixels = frame(8, 4, 9);
    writer.publish(&c, &pixels, Some((0, 3))).unwrap();
    writer.publish(&c, &pixels, None).unwrap();
    assert!(!writer.host_epoch_moved());
    region.host_reset();
    assert!(writer.host_epoch_moved());
    let table_seq = m.r32(G_TABLE_SEQ);
    assert!(writer.reclaim().is_empty());
    assert!(!writer.host_epoch_moved());
    assert!(m.r32(G_TABLE_SEQ) > table_seq);
    for window in [&a, &c] {
        let base = TABLE + window.slot() as u64 * SLOT_SIZE;
        assert_eq!(m.r32(base + S_STATE), STATE_LIVE);
        assert_eq!(m.r64(base + S_WINDOW), window.id(), "the same id");
    }
    assert_eq!(m.r32(TABLE + SLOT_SIZE + S_STATE), STATE_FREE);
    assert_eq!(writer.window(c.id()).unwrap().slot(), c.slot());
    // The unchanged picture is published again in full.
    assert_eq!(
        writer.publish(&c, &pixels, None).unwrap(),
        Published::Frame {
            seq: 1,
            rows: (0, 3)
        }
    );
    assert_eq!(front(&m, c.slot()).3, pixels);
}

#[test]
fn a_new_helper_raises_the_epoch_and_empties_the_table() {
    let mut region = TestRegion::new(2, 16);
    let m = region.memory();
    let mut first = start(&mut region);
    let old = first.claim(4, 4, Geometry::default()).unwrap();
    drop(first); // a helper that died without stop
    let mut second = start(&mut region);
    assert_eq!(second.helper_epoch(), 2);
    assert_eq!(m.r32(TABLE + S_STATE), STATE_FREE);
    let new = second.claim(4, 4, Geometry::default()).unwrap();
    assert_ne!(new.id(), old.id(), "a stale id never names a new window");
    second.tick();
    second.tick();
    assert_eq!(m.r64(G_HEARTBEAT), 2);
    second.stop();
    assert_eq!(m.r32(G_ACTIVE), 0);
    assert_eq!(m.r32(TABLE + S_STATE), STATE_FREE);
}

#[test]
fn the_heap_merges_freed_extents() {
    let mut heap = Heap::new(0x10000, 0x10000 + 8 * PAGE);
    let a = heap.alloc(1).unwrap();
    let b = heap.alloc(PAGE + 1).unwrap();
    let c = heap.alloc(PAGE).unwrap();
    assert_eq!(a, (0x10000, PAGE));
    assert_eq!(b, (0x10000 + PAGE, 2 * PAGE));
    assert_eq!(c.0, 0x10000 + 3 * PAGE);
    assert_eq!(heap.largest(), 4 * PAGE);
    heap.free(a);
    heap.free(c);
    assert_eq!(heap.largest(), 5 * PAGE, "c merged with the tail");
    assert!(heap.alloc(6 * PAGE).is_none());
    heap.free(b);
    assert_eq!(heap.largest(), 8 * PAGE, "all one extent again");
    assert_eq!(heap.available(), 8 * PAGE);
}

#[test]
#[should_panic(expected = "freed twice")]
fn the_heap_refuses_a_double_free() {
    let mut heap = Heap::new(0, 4 * PAGE);
    let a = heap.alloc(PAGE).unwrap();
    heap.free(a);
    heap.free(a);
}

#[test]
fn the_shadow_finds_the_rows_that_changed() {
    let mut shadow = Shadow::default();
    let mut pixels = frame(4, 5, 0);
    // Rows may carry padding past width * 4, as a mapped texture's do.
    let padded = |p: &[u8]| -> Vec<u8> {
        p.chunks(16)
            .flat_map(|r| r.iter().copied().chain([0xee; 8]))
            .collect()
    };
    let src = padded(&pixels);
    assert_eq!(shadow.update(4, 5, |y| &src[y * 24..]), Some((0, 4)));
    assert_eq!(shadow.update(4, 5, |y| &src[y * 24..]), None);
    pixels[16 + 3] = 9;
    pixels[3 * 16] = 9;
    let src = padded(&pixels);
    assert_eq!(shadow.update(4, 5, |y| &src[y * 24..]), Some((1, 3)));
    assert_eq!(shadow.pixels(), &pixels[..]);
    let small = frame(2, 2, 0);
    assert_eq!(shadow.update(2, 2, |y| &small[y * 8..]), Some((0, 1)));
    assert_eq!(shadow.size(), (2, 2));
}

#[test]
fn the_pipe_lines_round_trip() {
    for msg in [
        ToHelper::Watch {
            session: 3,
            job: 0x2a4,
        },
        ToHelper::Unwatch { session: 3 },
        ToHelper::Raise { id: 1 << 33 | 5 },
        ToHelper::Focus { id: 7, seq: 9 },
        ToHelper::Close { id: 7 },
        ToHelper::Resize {
            id: 7,
            width: 1024,
            height: 700,
        },
        ToHelper::Drop {
            id: 7,
            x: 12,
            y: 34,
            paths: vec!["C:\\Users\\d\\vmlab-drops\\1-2\\a \"b\".txt".into()],
        },
    ] {
        assert_eq!(ToHelper::parse(&msg.line()), Some(msg));
    }
    for msg in [
        FromHelper::Ready {
            slots: 32,
            adapter: "Microsoft Basic Render Driver".into(),
            build: 26100,
        },
        FromHelper::Opened(Opened {
            session: 1,
            id: 1 << 32 | 1,
            pid: 4242,
            title: "Untitled - Notepad".into(),
            width: 800,
            height: 600,
            parent: 0,
            resizable: true,
            popup: false,
            x: -7,
            y: 0,
            dpi: 144,
        }),
        FromHelper::Opened(Opened {
            session: 1,
            id: 1 << 32 | 2,
            pid: 4242,
            title: String::new(),
            width: 120,
            height: 90,
            parent: 1 << 32 | 1,
            resizable: false,
            popup: true,
            x: 300,
            y: 200,
            dpi: 144,
        }),
        FromHelper::Changed(Changed {
            session: 1,
            id: 2,
            title: "x \"y\"\n".into(),
            minimized: true,
            focused: false,
            suspended: true,
            x: 5,
            y: -3,
            dpi: 96,
        }),
        FromHelper::DropFolder {
            session: 1,
            path: r"C:\Users\d\Downloads\vmlab-drops\1-2".into(),
        },
        FromHelper::Dropped {
            id: 2,
            ok: false,
            detail: "the window took no drop".into(),
        },
        FromHelper::Closed { session: 1, id: 2 },
        FromHelper::Refused {
            session: 1,
            id: 0,
            title: String::new(),
            reason: "no window".into(),
        },
        FromHelper::Focused {
            id: 2,
            seq: 1,
            ok: true,
            how: "attach".into(),
        },
        FromHelper::Step("device: map".into()),
        FromHelper::Log("x".into()),
        FromHelper::Failed("no window device".into()),
    ] {
        assert_eq!(FromHelper::parse(&msg.line()), Some(msg));
    }
    assert_eq!(
        ToHelper::parse("{\"watch\":{\"session\":-1,\"job\":1}}"),
        None
    );
    assert_eq!(ToHelper::parse("{\"reboot\":1}"), None);
    assert_eq!(
        ToHelper::parse("{\"resize\":{\"id\":1,\"width\":-1,\"height\":2}}"),
        None
    );
    // A line with no popup and no position (a helper before P2).
    assert!(matches!(
        FromHelper::parse(
            "{\"opened\":{\"session\":1,\"id\":2,\"pid\":3,\"title\":\"\",\"width\":1,\"height\":1,\"parent\":0,\"resizable\":false,\"dpi\":96}}"
        ),
        Some(FromHelper::Opened(Opened {
            popup: false,
            x: 0,
            y: 0,
            ..
        }))
    ));
    assert_eq!(FromHelper::parse("not json"), None);
}

/// The helper's lines become the app channel's records of B3 to B5, and the
/// host's requests become the helper's lines (AC7).
#[test]
fn the_helper_lines_become_app_records() {
    use vmlab_agent_proto::app::AppRecord;
    let opened = |parent| {
        FromHelper::Opened(Opened {
            session: 1,
            id: 9,
            pid: 4242,
            title: "Character Map".into(),
            width: 500,
            height: 400,
            parent,
            resizable: false,
            popup: parent != 0,
            x: 10,
            y: 20,
            dpi: 120,
        })
        .record()
    };
    assert_eq!(
        opened(0),
        Some(Ok(AppRecord::WindowOpened {
            id: 9,
            pid: 4242,
            title: "Character Map".into(),
            width: 500,
            height: 400,
            parent: None,
            resizable: false,
            popup: false,
            x: 10,
            y: 20,
            dpi: Some(120),
        }))
    );
    assert!(matches!(
        opened(3),
        Some(Ok(AppRecord::WindowOpened {
            parent: Some(3),
            popup: true,
            ..
        }))
    ));
    assert_eq!(
        FromHelper::Changed(Changed {
            session: 1,
            id: 9,
            title: "t".into(),
            minimized: false,
            focused: true,
            suspended: true,
            x: -4,
            y: 8,
            dpi: 144,
        })
        .record(),
        Some(Ok(AppRecord::WindowChanged {
            id: 9,
            title: Some("t".into()),
            minimized: Some(false),
            focused: Some(true),
            suspended: Some(true),
            x: Some(-4),
            y: Some(8),
            dpi: Some(144),
        }))
    );
    // AC10: the drop folder and the answer to a drop.
    let folder = FromHelper::DropFolder {
        session: 1,
        path: r"C:\d".into(),
    };
    assert_eq!(folder.session(), Some(1));
    assert_eq!(
        folder.record(),
        Some(Ok(AppRecord::DropFolder {
            path: r"C:\d".into()
        }))
    );
    assert_eq!(
        FromHelper::Dropped {
            id: 9,
            ok: true,
            detail: "copy".into()
        }
        .record(),
        Some(Ok(AppRecord::Dropped {
            id: 9,
            ok: true,
            detail: "copy".into()
        }))
    );
    assert_eq!(
        ToHelper::of_record(&AppRecord::Drop {
            id: 9,
            x: 1,
            y: 2,
            paths: vec![r"C:\d\a".into()],
        }),
        Some(ToHelper::Drop {
            id: 9,
            x: 1,
            y: 2,
            paths: vec![r"C:\d\a".into()],
        })
    );
    assert_eq!(
        FromHelper::Closed { session: 1, id: 9 }.record(),
        Some(Ok(AppRecord::WindowClosed { id: 9 }))
    );
    assert_eq!(
        FromHelper::Refused {
            session: 1,
            id: 9,
            title: "Big".into(),
            reason: "larger than the maximum".into(),
        }
        .record(),
        Some(Ok(AppRecord::WindowRefused {
            reason: "Big: larger than the maximum".into()
        }))
    );
    assert_eq!(
        FromHelper::Refused {
            session: 1,
            id: 0,
            title: String::new(),
            reason: "no window in time".into(),
        }
        .record(),
        Some(Ok(AppRecord::WindowRefused {
            reason: "no window in time".into()
        }))
    );
    assert_eq!(
        FromHelper::Focused {
            id: 9,
            seq: 4,
            ok: true,
            how: "plain".into()
        }
        .record(),
        Some(Ok(AppRecord::Focused {
            id: 9,
            seq: 4,
            ok: true
        }))
    );
    assert_eq!(
        FromHelper::Failed("gone".into()).record(),
        Some(Err("gone".into()))
    );
    let ready = FromHelper::Ready {
        slots: 32,
        adapter: String::new(),
        build: 26100,
    };
    assert_eq!(ready.record(), None);
    assert_eq!(
        FromHelper::Step("capture: WARP device".into()).record(),
        None
    );

    assert_eq!(
        ToHelper::of_record(&AppRecord::Focus { id: 9, seq: 4 }),
        Some(ToHelper::Focus { id: 9, seq: 4 })
    );
    assert_eq!(
        ToHelper::of_record(&AppRecord::Raise { id: 9 }),
        Some(ToHelper::Raise { id: 9 })
    );
    assert_eq!(
        ToHelper::of_record(&AppRecord::Close { id: 9 }),
        Some(ToHelper::Close { id: 9 })
    );
    assert_eq!(
        ToHelper::of_record(&AppRecord::Resize {
            id: 9,
            width: 640,
            height: 480
        }),
        Some(ToHelper::Resize {
            id: 9,
            width: 640,
            height: 480
        })
    );
    assert_eq!(
        ToHelper::of_record(&AppRecord::WindowClosed { id: 9 }),
        None
    );
}

fn seen(hwnd: u64, session: Option<u32>, title: &str) -> Seen {
    Seen {
        hwnd,
        pid: 100 + hwnd as u32,
        session,
        title: title.into(),
        width: 100,
        height: 50,
        eligible: true,
        ..Seen::default()
    }
}

#[test]
fn the_tracker_serves_eligible_windows_of_watched_sessions() {
    let t0 = Instant::now();
    let mut tracker = Tracker::default();
    tracker.watch(1, t0);
    tracker.watch(2, t0);
    let mut hidden = seen(4, Some(1), "hidden");
    hidden.eligible = false;
    let changes = tracker.update(
        vec![
            seen(1, Some(1), "a"),
            seen(2, None, "not in a job"),
            seen(3, Some(9), "another session"),
            hidden,
            seen(5, Some(2), "b"),
        ],
        t0,
    );
    assert_eq!(
        changes,
        vec![
            Change::Opened {
                hwnd: 1,
                session: 1
            },
            Change::Opened {
                hwnd: 5,
                session: 2
            },
        ]
    );
    // A new title, a new position and a new focus are changes; a new size
    // is not, since frames carry it.
    let mut a = seen(1, Some(1), "a*");
    a.width = 400;
    let mut b = seen(5, Some(2), "b");
    b.x = 9;
    let changes = tracker.update(vec![a.clone(), b.clone()], t0);
    assert_eq!(
        changes,
        vec![
            Change::Changed {
                hwnd: 1,
                session: 1
            },
            Change::Changed {
                hwnd: 5,
                session: 2
            }
        ]
    );
    assert_eq!(tracker.get(5).unwrap().x, 9);
    a.width = 500;
    assert!(tracker.update(vec![a.clone(), b.clone()], t0).is_empty());
    // AC10: a move to a monitor of another scale is a change.
    b.dpi = 144;
    assert_eq!(
        tracker.update(vec![a.clone(), b.clone()], t0),
        vec![Change::Changed {
            hwnd: 5,
            session: 2
        }]
    );
    b.focused = true;
    assert_eq!(
        tracker.update(vec![a.clone(), b.clone()], t0),
        vec![Change::Changed {
            hwnd: 5,
            session: 2
        }]
    );
    // Window 1 goes; session 2 ends with its window.
    assert_eq!(
        tracker.update(vec![b], t0),
        vec![Change::Closed {
            hwnd: 1,
            session: 1
        }]
    );
    assert_eq!(
        tracker.unwatch(2),
        vec![Change::Closed {
            hwnd: 5,
            session: 2
        }]
    );
    assert!(tracker.windows().next().is_none());
    // A forgotten window opens again.
    tracker.update(vec![a.clone()], t0);
    tracker.forget(1);
    assert_eq!(
        tracker.update(vec![a], t0),
        vec![Change::Opened {
            hwnd: 1,
            session: 1
        }]
    );
}

#[test]
fn a_session_with_no_window_in_time_is_reported_once() {
    let t0 = Instant::now();
    let mut tracker = Tracker::default();
    tracker.watch(1, t0);
    tracker.watch(2, t0);
    tracker.update(vec![seen(1, Some(2), "b")], t0);
    let just_before = t0 + NO_WINDOW_AFTER - Duration::from_millis(1);
    assert!(
        tracker
            .update(vec![seen(1, Some(2), "b")], just_before)
            .is_empty()
    );
    let at = t0 + NO_WINDOW_AFTER;
    assert_eq!(
        tracker.update(vec![seen(1, Some(2), "b")], at),
        vec![Change::NoWindow { session: 1 }]
    );
    assert!(
        tracker
            .update(vec![seen(1, Some(2), "b")], at + Duration::from_secs(60))
            .is_empty()
    );
}

/// A popup opens after the windows that are not popups, whatever its hwnd,
/// and finds its parent among them (P2: AC9).
#[test]
fn a_popup_opens_after_its_parent_and_finds_it() {
    let t0 = Instant::now();
    let mut tracker = Tracker::default();
    tracker.watch(1, t0);
    let mut menu = seen(2, Some(1), "");
    menu.popup = true;
    menu.pid = 50;
    let mut main = seen(7, Some(1), "main");
    main.pid = 50;
    let mut other = seen(9, Some(1), "other");
    other.pid = 50;
    other.focused = true;
    let mut helper = seen(11, Some(1), "helper");
    helper.pid = 51;
    assert_eq!(
        tracker.update(
            vec![menu.clone(), main.clone(), other.clone(), helper.clone()],
            t0
        ),
        vec![
            Change::Opened {
                hwnd: 7,
                session: 1
            },
            Change::Opened {
                hwnd: 9,
                session: 1
            },
            Change::Opened {
                hwnd: 11,
                session: 1
            },
            Change::Opened {
                hwnd: 2,
                session: 1
            },
        ]
    );
    let all = |_| true;
    // No owner: the focused window of its process.
    assert_eq!(tracker.parent_of(&menu, all), Some(9));
    // Without a slot, a window is no parent: the first of the process.
    assert_eq!(tracker.parent_of(&menu, |h| h != 9), Some(7));
    // Nothing of the process: the session's.
    assert_eq!(tracker.parent_of(&menu, |h| h == 11), Some(11));
    assert_eq!(tracker.parent_of(&menu, |_| false), None);
    // An owner with a slot wins, a popup owner too.
    let mut owned = menu.clone();
    owned.owner = 11;
    assert_eq!(tracker.parent_of(&owned, all), Some(11));
    owned.hwnd = 3;
    owned.owner = 2;
    assert_eq!(tracker.parent_of(&owned, all), Some(2));
    // A window is never its own parent.
    owned.owner = 3;
    assert_eq!(tracker.parent_of(&owned, all), Some(9));
    // A window that is not a popup has its owner or nothing.
    assert_eq!(tracker.parent_of(&main, all), None);
    let mut dialog = main.clone();
    dialog.hwnd = 12;
    dialog.owner = 7;
    assert_eq!(tracker.parent_of(&dialog, all), Some(7));
}

/// A host resize keeps the invisible borders and never grows the guest
/// desktop (W9, U7).
#[test]
fn a_host_resize_is_clamped_to_the_work_area_and_the_region() {
    use super::tracker::outer_size;
    // 7 px of invisible border left and right, 7 at the bottom.
    let (frame, outer) = ((640, 480), (654, 487));
    assert_eq!(
        outer_size((800, 600), frame, outer, (1920, 1040), (3840, 2160)),
        (814, 607)
    );
    assert_eq!(
        outer_size((2500, 1500), frame, outer, (1920, 1040), (3840, 2160)),
        (1934, 1047)
    );
    assert_eq!(
        outer_size((2500, 1500), frame, outer, (4000, 3000), (2048, 1024)),
        (2062, 1031)
    );
    assert_eq!(
        outer_size((0, 0), frame, outer, (1920, 1040), (3840, 2160)),
        (15, 8)
    );
    // A window rectangle smaller than its bounds adds nothing.
    assert_eq!(
        outer_size(
            (800, 600),
            (640, 480),
            (600, 400),
            (1920, 1040),
            (3840, 2160)
        ),
        (800, 600)
    );
}

/// U10: the desktop goes into the header under an even sequence, only when
/// it changed, and again after a host reset emptied the header.
#[test]
fn the_desktop_is_written_under_an_even_sequence_and_again_after_a_reset() {
    let mut region = TestRegion::new(1, 16);
    let m = region.memory();
    let mut writer = start(&mut region);
    assert_eq!(m.r32(G_DESKTOP_SEQ), 0, "nothing before the first desktop");
    let desktop = Desktop {
        x: -1280,
        y: -200,
        width: 3200,
        height: 1280,
    };
    assert!(writer.set_desktop(desktop));
    assert_eq!(m.r32(G_DESKTOP_SEQ), 2);
    assert_eq!(m.r32(G_DESKTOP) as i32, -1280);
    assert_eq!(m.r32(G_DESKTOP + 4) as i32, -200);
    assert_eq!((m.r32(G_DESKTOP + 8), m.r32(G_DESKTOP + 12)), (3200, 1280));
    assert!(!writer.set_desktop(desktop));
    assert_eq!(m.r32(G_DESKTOP_SEQ), 2, "unchanged: not written");
    // The host's reset writes the header again with no desktop.
    region.host_reset();
    for offset in (G_DESKTOP_SEQ..G_DESKTOP + 16).step_by(4) {
        m.w32(offset, 0);
    }
    writer.reclaim();
    assert_eq!(m.r32(G_DESKTOP_SEQ), 2);
    assert_eq!(m.r32(G_DESKTOP + 8), 3200);
}
