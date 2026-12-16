use super::*;

#[test]
fn partial_compose_reuses_released_pixels_and_preserves_held_frames() {
    let gpu = Gpu::new("gpu");
    let mut state = gpu.state.lock();
    state.native = true;
    state.scanout = Some((
        1,
        Rect {
            x: 0,
            y: 0,
            w: 35,
            h: 17,
        },
    ));
    state.resources.insert(
        1,
        Resource {
            width: 35,
            height: 17,
            format: 2,
            pixels: vec![0; 35 * 17 * 4],
            backing: Vec::new(),
        },
    );
    let initial = state.frame_2d().unwrap();

    let mut flush = |x, y, value| {
        let offset = ((y * 35 + x) * 4) as usize;
        state.resources.get_mut(&1).unwrap().pixels[offset] = value;
        state.flushes.push(Rect { x, y, w: 1, h: 1 });
        state.dirty = true;
        state.frame_2d().unwrap()
    };
    let first = flush(0, 0, 10);
    let second = flush(16, 0, 20);
    assert_eq!(initial.pixels[0], 0);
    assert_eq!(first.pixels[16 * 4], 0);
    assert_eq!(second.pixels[0], 10);
    assert_eq!(second.pixels[16 * 4], 20);
    let reusable = first.pixels.as_ptr();
    drop(first);

    let third = flush(34, 16, 30);
    assert_eq!(third.pixels.as_ptr(), reusable);
    assert_eq!(third.pixels[0], 10);
    assert_eq!(third.pixels[16 * 4], 20);
    assert_eq!(third.pixels[(16 * 35 + 34) * 4], 30);
    assert_eq!(
        third.damage,
        [crate::display::Damage {
            x: 32,
            y: 16,
            width: 3,
            height: 1
        }]
    );
    assert_eq!(second.pixels[(16 * 35 + 34) * 4], 0);
    let unchanged = flush(34, 16, 30);
    assert!(Arc::ptr_eq(&third.pixels, &unchanged.pixels));
    assert!(unchanged.damage.is_empty());
}

#[test]
fn strided_transfer_visits_each_backing_entry_once() {
    let mem = GuestMemory::from_ranges(&[(GuestAddress(0), 65536)]).unwrap();
    let visits = std::cell::Cell::new(0);
    let entries = (0..MAX_ENTRIES)
        .map(|i| ((i * 3) as u64, 3))
        .inspect(|_| visits.set(visits.get() + 1));
    // Start late in the list. Each pixel crosses an entry boundary and the
    // four-byte gap can skip a whole entry. End exactly at the backing limit.
    let rows = 2160;
    let offset = MAX_ENTRIES * 3 - (rows - 1) * 8 - 4;
    for row in 0..rows {
        let addr = GuestAddress((offset + row * 8) as u64);
        mem.write_slice(&(row as u32).to_le_bytes(), addr).unwrap();
    }
    let mut pixels = vec![0; rows * 4];
    read_backing(&mem, entries, offset as u64, 8, 4, &mut pixels).unwrap();
    assert_eq!(visits.get(), MAX_ENTRIES);
    for (row, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
        assert_eq!(*pixel, (row as u32).to_le_bytes());
    }
}

#[test]
fn backing_entries_are_bounded_across_resources() {
    let gpu = Gpu::new("gpu");
    let mem = GuestMemory::from_ranges(&[(GuestAddress(0), 4096)]).unwrap();
    let mut state = gpu.state.lock();
    for id in 1..=2 {
        state.resources.insert(
            id,
            Resource {
                width: 1,
                height: 1,
                format: 1,
                pixels: vec![0; 4],
                backing: vec![],
            },
        );
    }
    let attach = |id: u32, count: usize| {
        let mut req = vec![0; 24];
        req[..4].copy_from_slice(&0x106u32.to_le_bytes());
        req.extend_from_slice(&id.to_le_bytes());
        req.extend_from_slice(&(count as u32).to_le_bytes());
        for _ in 0..count {
            req.extend_from_slice(&0u64.to_le_bytes());
            req.extend_from_slice(&1u32.to_le_bytes());
            req.extend_from_slice(&0u32.to_le_bytes());
        }
        req
    };
    assert!(state.command(&mem, 0, &attach(1, MAX_ENTRIES)).is_ok());
    for _ in 0..100 {
        assert_eq!(state.command(&mem, 0, &attach(2, 1)), Err(INVALID));
    }
    assert_eq!(
        state
            .resources
            .values()
            .map(|r| r.backing.len())
            .sum::<usize>(),
        MAX_ENTRIES
    );
    let mut detach = vec![0; 24];
    detach[..4].copy_from_slice(&0x107u32.to_le_bytes());
    detach.extend_from_slice(&1u32.to_le_bytes());
    detach.extend_from_slice(&0u32.to_le_bytes());
    assert!(state.command(&mem, 0, &detach).is_ok());
    assert!(state.command(&mem, 0, &attach(2, 1)).is_ok());
}

#[test]
fn edid_has_valid_checksum_and_preferred_timing() {
    for (w, h) in [(1024, 768), (1920, 1080), (3840, 2160)] {
        let e = edid(w, h);
        for block in e.as_chunks::<128>().0 {
            assert_eq!(block.iter().fold(0u8, |a, b| a.wrapping_add(*b)), 0);
        }
        assert_eq!(u32::from(e[56]) | (u32::from(e[58] >> 4) << 8), w);
        assert_eq!(u32::from(e[59]) | (u32::from(e[61] >> 4) << 8), h);
        assert_eq!(&e[..8], &[0, 255, 255, 255, 255, 255, 255, 0]);
    }
}

#[test]
fn edid_external_decoder_matches_qemu_reference_when_available() {
    use std::process::Command;
    if Command::new("edid-decode").arg("--help").output().is_err() {
        eprintln!("SKIP EDID conformance: edid-decode missing");
        return;
    }
    let decode = |bytes: &[u8]| {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(bytes).unwrap();
        Command::new("edid-decode")
            .arg("--check")
            .arg(file.path())
            .output()
            .unwrap()
    };
    let reference = decode(&edid(1280, 800));
    let reference_text = String::from_utf8(reference.stdout).unwrap();
    // The captured QEMU CTA block lacks a VCDB. D30 preserves that byte-for-byte;
    // resized timings must not add decoder failures to the reference's failures.
    eprintln!("QEMU reference EDID decoder status: {}", reference.status);
    let failures = |text: &str| {
        text.split_once("\nFailures:\n")
            .map(|(_, errors)| errors.to_owned())
    };
    for (w, h) in [(1024, 768), (1920, 1080), (3840, 2160)] {
        let result = decode(&edid(w, h));
        let output = String::from_utf8(result.stdout).unwrap();
        assert_eq!(result.status, reference.status, "{output}");
        assert_eq!(failures(&output), failures(&reference_text), "{output}");
    }
}

#[test]
fn all_formats_convert_to_bgra() {
    for (format, pixels) in [
        (1, [1, 2, 3, 4]),
        (2, [1, 2, 3, 0]),
        (3, [4, 3, 2, 1]),
        (4, [0, 3, 2, 1]),
        (67, [3, 2, 1, 4]),
        (68, [0, 1, 2, 3]),
        (121, [4, 1, 2, 3]),
        (134, [3, 2, 1, 0]),
    ] {
        let r = Resource {
            width: 1,
            height: 1,
            format,
            pixels: pixels.to_vec(),
            backing: vec![],
        };
        let alpha = if matches!(format, 2 | 4 | 68 | 134) {
            255
        } else {
            4
        };
        assert_eq!(r.pixel(0), [1, 2, 3, alpha]);
    }
}

#[test]
fn snapshot_publishes_pending_flush_without_guest_activity() {
    #[derive(Default)]
    struct Sink(parking_lot::Mutex<Vec<ScanoutUpdate>>);

    impl DisplaySink for Sink {
        fn needs_cpu(&self) -> bool {
            true
        }

        fn update(&self, frame: ScanoutUpdate) {
            self.0.lock().push(frame);
        }
    }

    let gpu = Gpu::new("gpu");
    let original = Arc::new(Sink::default());
    let rect = Rect {
        x: 0,
        y: 0,
        w: 1,
        h: 1,
    };
    {
        let mut s = gpu.state.lock();
        s.display = Some(original.clone());
        // Record pacing requests without a thread that could publish before save.
        s.pacer = Some(Arc::new(pacer::Pacer::default()));
        s.native = true;
        s.scanout = Some((1, rect));
        s.resources.insert(
            1,
            Resource {
                width: 1,
                height: 1,
                format: 2,
                pixels: vec![0; 4],
                backing: vec![],
            },
        );
        s.publish_scanout(1);
        s.resources.get_mut(&1).unwrap().pixels = vec![42, 42, 42, 0];

        let mem = GuestMemory::from_ranges(&[(GuestAddress(0), 4096)]).unwrap();
        let mut flush = vec![0; 24];
        flush[..4].copy_from_slice(&0x104u32.to_le_bytes());
        for word in [0u32, 0, 1, 1, 1, 0] {
            flush.extend_from_slice(&word.to_le_bytes());
        }
        assert!(s.command(&mem, 0, &flush).is_ok());
        s.schedule_flush(2);
    }
    let saved = gpu.save_state().unwrap();
    assert_eq!(original.0.lock().len(), 1);

    for attach_before_restore in [true, false] {
        let mut restored = Gpu::new("restored");
        let sink = Arc::new(Sink::default());
        if attach_before_restore {
            restored.set_display_sink(sink.clone());
        }
        restored.restore_state(&saved).unwrap();
        if !attach_before_restore {
            restored.set_display_sink(sink.clone());
        }

        let updates = sink.0.lock();
        let [update] = updates.as_slice() else {
            panic!("expected one restored frame, got {}", updates.len());
        };
        assert_eq!(update.timestamp_ns, 2);
        let ScanoutPixels::Shm(frame) = &update.pixels else {
            panic!("expected a restored 2D scanout");
        };
        assert_eq!(frame.pixels.as_slice(), [42, 42, 42, 0]);
        assert!(restored.state.lock().flush_pending.is_none());
    }
}

#[test]
fn restores_gpu_snapshot_without_flush_state() {
    let mut gpu = Gpu::new("gpu");
    gpu.request_size(1920, 1080).unwrap();
    let mut old = gpu.save_state().unwrap();
    old[4] = 1;
    assert_eq!(old.pop(), Some(0));
    gpu.request_size(1024, 768).unwrap();
    gpu.restore_state(&old).unwrap();
    let restored = gpu.state.lock();
    assert_eq!(restored.preferred, (1920, 1080));
    assert!(restored.flush_pending.is_none());
}

#[test]
fn invalid_snapshots_do_not_change_gpu() {
    let mut gpu = Gpu::new("gpu");
    gpu.request_size(1920, 1080).unwrap();
    let state = gpu.save_state().unwrap();
    for n in 0..state.len() {
        assert!(gpu.restore_state(&state[..n]).is_err());
        assert_eq!(gpu.save_state().unwrap(), state);
    }
    let mut state = state;
    state[0] = 0;
    assert!(gpu.restore_state(&state).is_err());
}

fn ordered_flip(scanout: u32, id: u32, frame: u64) -> Vec<u8> {
    let mut request = vec![0; 24];
    request[..4].copy_from_slice(&CMD_ORDERED_FLIP.to_le_bytes());
    for word in [scanout, id, 0, 0, 1, 1] {
        request.extend_from_slice(&word.to_le_bytes());
    }
    request.extend_from_slice(&frame.to_le_bytes());
    request
}

#[test]
fn the_ordered_flip_is_offered_and_refused_until_the_driver_acks_it() {
    let mut gpu = Gpu::new("gpu");
    let bit = 1u64 << ORDERED_FLIP_FEATURE;
    assert_ne!(gpu.features() & bit, 0);
    let mem = GuestMemory::from_ranges(&[(GuestAddress(0), 4096)]).unwrap();

    // A driver that does not know the bit, as Linux's: the command is refused.
    gpu.ack_features(gpu.features() & !bit);
    assert_eq!(
        gpu.state.lock().command(&mem, 0, &ordered_flip(0, 1, 1)),
        Err(INVALID)
    );

    gpu.ack_features(gpu.features());
    assert_ne!(gpu.state.lock().acked & bit, 0);
    assert_eq!(
        gpu.state.lock().command(&mem, 0, &ordered_flip(1, 1, 1)),
        Err(SCANOUT)
    );
    // A short request is refused, not read past its end.
    let mut short = ordered_flip(0, 1, 1);
    short.truncate(50);
    assert_eq!(gpu.state.lock().command(&mem, 0, &short), Err(INVALID));

    gpu.reset();
    assert_eq!(gpu.state.lock().acked & bit, 0);
}

#[test]
fn an_ordered_flip_is_published_before_it_is_answered() {
    #[derive(Default)]
    struct Sink(parking_lot::Mutex<Vec<ScanoutUpdate>>);

    impl DisplaySink for Sink {
        fn needs_cpu(&self) -> bool {
            true
        }

        fn update(&self, frame: ScanoutUpdate) {
            self.0.lock().push(frame);
        }
    }

    let mut gpu = Gpu::new("gpu");
    gpu.ack_features(gpu.features());
    let sink = Arc::new(Sink::default());
    let mem = GuestMemory::from_ranges(&[(GuestAddress(0), 4096)]).unwrap();
    let rect = Rect {
        x: 0,
        y: 0,
        w: 1,
        h: 1,
    };
    let mut s = gpu.state.lock();
    s.display = Some(sink.clone());
    // A frame thread that never runs: a plain flush only waits for it.
    s.pacer = Some(Arc::new(pacer::Pacer::default()));
    s.native = true;
    s.scanout = Some((1, rect));
    s.resources.insert(
        1,
        Resource {
            width: 1,
            height: 1,
            format: 2,
            pixels: vec![1, 1, 1, 0],
            backing: vec![],
        },
    );

    let mut flush = vec![0; 24];
    flush[..4].copy_from_slice(&0x104u32.to_le_bytes());
    for word in [0u32, 0, 1, 1, 1, 0] {
        flush.extend_from_slice(&word.to_le_bytes());
    }
    assert!(s.command(&mem, 0, &flush).is_ok());
    s.schedule_flush(1);
    assert!(
        sink.0.lock().is_empty(),
        "a plain flush is left to the pacer"
    );

    s.resources.get_mut(&1).unwrap().pixels = vec![42, 42, 42, 0];
    assert_eq!(
        s.command(&mem, 0, &ordered_flip(0, 1, 7)),
        Ok((NODATA, Vec::new()))
    );
    let updates = sink.0.lock();
    let [update] = updates.as_slice() else {
        panic!("expected one published frame, got {}", updates.len());
    };
    let ScanoutPixels::Shm(frame) = &update.pixels else {
        panic!("expected a 2D scanout");
    };
    assert_eq!(frame.pixels.as_slice(), [42, 42, 42, 0]);
    // The flip's frame holds the earlier flush too: none is left pending.
    assert!(s.flush_pending.is_none());
}

fn present_copy(src: u32, dst: u32, boxes: &[[u32; 6]]) -> Vec<u8> {
    let mut request = vec![0; 24];
    request[..4].copy_from_slice(&CMD_PRESENT_COPY.to_le_bytes());
    for word in [src, dst] {
        request.extend_from_slice(&word.to_le_bytes());
    }
    request.extend_from_slice(&0u64.to_le_bytes());
    request.extend_from_slice(&0u64.to_le_bytes());
    for word in [64, 64, 1, 4, boxes.len() as u32, 0] {
        request.extend_from_slice(&word.to_le_bytes());
    }
    for b in boxes {
        for word in b {
            request.extend_from_slice(&word.to_le_bytes());
        }
    }
    request
}

#[test]
fn the_present_copy_is_refused_until_the_driver_acks_the_bit() {
    let mut gpu = Gpu::new("gpu");
    let bit = 1u64 << ORDERED_FLIP_FEATURE;
    let mem = GuestMemory::from_ranges(&[(GuestAddress(0), 4096)]).unwrap();
    let copy = present_copy(1, 2, &[[0, 0, 0, 0, 4, 4]]);

    gpu.ack_features(gpu.features() & !bit);
    assert_eq!(gpu.state.lock().command(&mem, 0, &copy), Err(INVALID));

    // Acked, but a 2D device has no renderer resources to copy between.
    gpu.ack_features(gpu.features());
    assert_eq!(gpu.state.lock().command(&mem, 0, &copy), Err(INVALID));
    // A request without boxes, or cut short, is refused before any lookup.
    assert_eq!(
        gpu.state.lock().command(&mem, 0, &present_copy(1, 2, &[])),
        Err(INVALID)
    );
    let mut short = copy.clone();
    short.truncate(80);
    assert_eq!(gpu.state.lock().command(&mem, 0, &short), Err(INVALID));
}

/// A driver's view of the control queue: a 16-entry split queue at fixed
/// guest addresses, and the memory it builds chains in.
struct QueueFixture {
    gpu: Gpu,
    mem: GuestMemory,
    interrupt: Arc<Notifies>,
    submitted: u16,
}

#[derive(Default)]
struct Notifies(parking_lot::Mutex<Vec<u16>>);

impl VirtioInterrupt for Notifies {
    fn notify_queue(&self, queue: u16) {
        self.0.lock().push(queue);
    }
    fn notify_config(&self) {}
}

const DESC: u64 = 0x1000;
const AVAIL: u64 = 0x2000;
const USED: u64 = 0x3000;

impl QueueFixture {
    fn new(features: u64) -> Self {
        Self::with_gpu(Gpu::new("gpu"), features)
    }

    fn with_gpu(mut gpu: Gpu, features: u64) -> Self {
        let mem = GuestMemory::from_ranges(&[(GuestAddress(0), 1 << 20)]).unwrap();
        let interrupt = Arc::new(Notifies::default());
        gpu.ack_features(features);
        let queues = [(DESC, AVAIL, USED), (0x8000, 0x9000, 0xa000)]
            .into_iter()
            .map(|(desc, avail, used)| {
                let mut q = Queue::new(16).unwrap();
                q.set_size(16);
                q.set_desc_table_address(Some(desc as u32), Some(0));
                q.set_avail_ring_address(Some(avail as u32), Some(0));
                q.set_used_ring_address(Some(used as u32), Some(0));
                q.set_ready(true);
                q
            })
            .collect();
        gpu.activate(
            mem.clone(),
            interrupt.clone() as Arc<dyn VirtioInterrupt>,
            queues,
        )
        .unwrap();
        Self {
            gpu,
            mem,
            interrupt,
            submitted: 0,
        }
    }

    fn write_desc(&self, i: u16, addr: u64, len: u32, flags: u16, next: u16) {
        let mut raw = [0u8; 16];
        raw[..8].copy_from_slice(&addr.to_le_bytes());
        raw[8..12].copy_from_slice(&len.to_le_bytes());
        raw[12..14].copy_from_slice(&flags.to_le_bytes());
        raw[14..16].copy_from_slice(&next.to_le_bytes());
        self.mem
            .write_slice(&raw, GuestAddress(DESC + u64::from(i) * 16))
            .unwrap();
    }

    /// Put `request` in a chain at descriptors `head` and `head + 1`, with
    /// a response buffer of `response` bytes, and make it available.
    fn put(&mut self, head: u16, request: &[u8], response: u32) {
        let base = 0x10000 + u64::from(head) * 0x1000;
        self.mem.write_slice(request, GuestAddress(base)).unwrap();
        self.mem
            .write_slice(&vec![0xee; response as usize], GuestAddress(base + 0x800))
            .unwrap();
        self.write_desc(head, base, request.len() as u32, 1, head + 1);
        self.write_desc(head + 1, base + 0x800, response, 2, 0);
        let slot = u64::from(self.submitted % 16);
        self.mem
            .write_slice(&head.to_le_bytes(), GuestAddress(AVAIL + 4 + slot * 2))
            .unwrap();
        self.submitted += 1;
        self.mem
            .write_slice(&self.submitted.to_le_bytes(), GuestAddress(AVAIL + 2))
            .unwrap();
    }

    fn notify(&mut self) {
        self.gpu.queue_notify(0);
    }

    fn used(&self) -> u16 {
        self.mem.read_obj::<u16>(GuestAddress(USED + 2)).unwrap()
    }

    /// The head and length of used entry `slot`.
    fn used_entry(&self, slot: u64) -> (u32, u32) {
        (
            self.mem
                .read_obj(GuestAddress(USED + 4 + slot * 8))
                .unwrap(),
            self.mem
                .read_obj(GuestAddress(USED + 8 + slot * 8))
                .unwrap(),
        )
    }

    fn response(&self, head: u16, len: usize) -> Vec<u8> {
        let mut out = vec![0; len];
        let base = 0x10000 + u64::from(head) * 0x1000 + 0x800;
        self.mem.read_slice(&mut out, GuestAddress(base)).unwrap();
        out
    }
}

#[test]
fn avail_idx_far_ahead_does_not_spin() {
    let f = QueueFixture::new(0);
    f.mem
        .write_slice(&0x8000u16.to_le_bytes(), GuestAddress(AVAIL + 2))
        .unwrap();
    let used = f.mem.clone();
    let mut gpu = f.gpu;
    let returned = crate::virtio::testing::returns_in_time(move || gpu.queue_notify(0));
    assert!(returned.is_some(), "queue_notify spins on a broken ring");
    assert_eq!(used.read_obj::<u16>(GuestAddress(USED + 2)).unwrap(), 0);
    assert!(f.interrupt.0.lock().is_empty());
}

fn vblank_wait(scanout: u32) -> Vec<u8> {
    let mut request = vec![0; 24];
    request[..4].copy_from_slice(&CMD_VBLANK.to_le_bytes());
    request.extend_from_slice(&scanout.to_le_bytes());
    request.extend_from_slice(&0u32.to_le_bytes());
    request
}

fn display_info() -> Vec<u8> {
    let mut request = vec![0; 24];
    request[..4].copy_from_slice(&0x100u32.to_le_bytes());
    request
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
}

#[test]
fn vblank_keeps_only_spans_needed_for_the_reply() {
    let mut f = QueueFixture::new(FEATURES);
    f.gpu.state.lock().vblank = Some(Arc::new(vblank::Clock::idle()));
    f.put(0, &vblank_wait(0), 48);
    f.write_desc(1, 0x10800, 0, 3, 2);
    f.write_desc(2, 0x10800, 16, 3, 3);
    f.write_desc(3, 0x10810, 32, 3, 4);
    f.write_desc(4, 0x10830, 64, 2, 0);
    f.notify();

    let state = f.gpu.state.lock();
    assert_eq!(
        state.vblank_waits[0].response,
        [(GuestAddress(0x10800), 16), (GuestAddress(0x10810), 32)]
    );
}

#[test]
fn a_vblank_wait_is_held_until_a_tick_without_holding_the_commands_behind_it() {
    let mut f = QueueFixture::new(FEATURES);
    // No clock thread: the test is the clock.
    f.gpu.state.lock().vblank = Some(Arc::new(vblank::Clock::idle()));
    f.put(0, &vblank_wait(0), 48);
    f.put(2, &display_info(), 408);
    f.notify();

    // The command behind the wait is answered, the wait is not.
    assert_eq!(f.used(), 1);
    assert_eq!(f.used_entry(0).0, 2);
    assert_eq!(u32_at(&f.response(2, 24), 0), 0x1101);
    assert_eq!(f.response(0, 48), vec![0xee; 48]);
    assert_eq!(f.gpu.state.lock().vblank_waits.len(), 1);

    let notified = f.interrupt.0.lock().len();
    let tick = vblank::Tick {
        sequence: 7,
        timestamp_ns: 123_456_789,
    };
    assert!(f.gpu.state.lock().answer_vblanks(tick));
    assert_eq!(f.used(), 2);
    assert_eq!(f.used_entry(1), (0, vblank::RESPONSE_LEN));
    let response = f.response(0, 48);
    assert_eq!(u32_at(&response, 0), RESP_OK_VBLANK);
    assert_eq!(u64_at(&response, 24), 7);
    assert_eq!(u64_at(&response, 32), 123_456_789);
    assert_eq!(u32_at(&response, 40), 16_666_666);
    assert_eq!(u32_at(&response, 44), 0);
    assert!(
        f.interrupt.0.lock().len() > notified,
        "the guest is interrupted"
    );

    // A tick with no wait held answers nothing.
    assert!(!f.gpu.state.lock().answer_vblanks(tick));
    assert_eq!(f.used(), 2);
}

#[test]
fn a_vblank_wait_is_refused_without_the_bit_a_scanout_or_room_for_its_answer() {
    let bit = 1u64 << ORDERED_FLIP_FEATURE;
    let mut fenced = vblank_wait(0);
    fenced[4] = 1;
    for (features, request, room, error) in [
        (FEATURES & !bit, vblank_wait(0), 48, INVALID),
        (FEATURES, vblank_wait(1), 48, SCANOUT),
        (FEATURES, fenced, 48, INVALID),
        (FEATURES, vblank_wait(0), 40, INVALID),
        (FEATURES, vblank_wait(0)[..28].to_vec(), 48, INVALID),
    ] {
        let mut f = QueueFixture::new(features);
        f.put(0, &request, room);
        f.notify();
        assert_eq!(f.used(), 1, "a refused wait is answered at once");
        assert_eq!(f.used_entry(0), (0, 24));
        assert_eq!(u32_at(&f.response(0, 24), 0), error);
        assert!(f.gpu.state.lock().vblank_waits.is_empty());
    }
}

#[test]
fn a_short_response_buffer_gets_an_error_header() {
    let mut f = QueueFixture::new(FEATURES);
    // Room for the header, not for the display info behind it.
    f.put(0, &display_info(), 24);
    f.notify();
    assert_eq!(f.used(), 1);
    assert_eq!(f.used_entry(0), (0, 24));
    assert_eq!(u32_at(&f.response(0, 24), 0), INVALID);
}

#[test]
fn a_reset_drops_the_held_vblank_waits() {
    let mut f = QueueFixture::new(FEATURES);
    f.gpu.state.lock().vblank = Some(Arc::new(vblank::Clock::idle()));
    f.put(0, &vblank_wait(0), 48);
    f.notify();
    assert_eq!(f.gpu.state.lock().vblank_waits.len(), 1);
    f.gpu.reset();
    assert!(f.gpu.state.lock().vblank_waits.is_empty());
    assert!(!f.gpu.state.lock().answer_vblanks(vblank::Tick {
        sequence: 1,
        timestamp_ns: 1,
    }));
}

/// A guest that publishes one head again and again: the queue holds no more
/// waits than its size, and each surplus chain is refused at once.
#[test]
fn held_vblank_waits_are_bounded_by_the_queue_size() {
    let mut f = QueueFixture::new(FEATURES);
    f.gpu.state.lock().vblank = Some(Arc::new(vblank::Clock::idle()));
    for _ in 0..40 {
        f.put(0, &vblank_wait(0), 48);
        f.notify();
    }
    assert_eq!(f.gpu.state.lock().vblank_waits.len(), 16);
    assert_eq!(f.used(), 24, "the surplus chains are answered at once");
    assert_eq!(f.used_entry(0), (0, 24));
    assert_eq!(u32_at(&f.response(0, 24), 0), OUT_OF_MEMORY);

    // A tick answers the held waits and makes room again.
    assert!(f.gpu.state.lock().answer_vblanks(vblank::Tick {
        sequence: 1,
        timestamp_ns: 1,
    }));
    assert_eq!(f.used(), 40);
    f.put(0, &vblank_wait(0), 48);
    f.notify();
    assert_eq!(f.gpu.state.lock().vblank_waits.len(), 1);
}

/// The fence twin: the fences and the waits of one queue share its size.
#[test]
fn held_fences_are_bounded_by_the_queue_size() {
    let mut f = QueueFixture::new(FEATURES);
    f.gpu.state.lock().vblank = Some(Arc::new(vblank::Clock::idle()));
    f.put(0, &vblank_wait(0), 48);
    f.notify();
    let fence = |queue| PendingFence {
        queue,
        head: 2,
        len: 24,
        flags: 3,
        id: 1,
        ctx: 1,
        ring: 0,
    };
    let mut s = f.gpu.state.lock();
    let held = (0..40).filter(|_| s.hold_fence(fence(0))).count();
    assert_eq!(held, 15, "one of the 16 places holds the vblank wait");
    assert_eq!(s.fences.len(), 15);
    // The cursor queue has its own places, and no queue has none.
    assert!(s.hold_fence(fence(1)));
    assert!(!s.hold_fence(fence(2)));
}

#[test]
fn the_frame_clock_ticks_at_60_hz_from_its_start_and_never_twice() {
    use std::time::Duration;
    let period = Duration::from_nanos(16_666_667);
    assert_eq!(vblank::next_tick(Duration::ZERO, None), 1);
    assert_eq!(vblank::next_tick(period / 2, None), 1);
    assert_eq!(vblank::next_tick(period, None), 2);
    assert_eq!(vblank::next_tick(period * 600 + period / 3, None), 601);
    // A wait that arrives after a tick it was answered at gets the next one.
    assert_eq!(vblank::next_tick(period / 2, Some(1)), 2);
    assert_eq!(vblank::next_tick(period * 9, Some(3)), 10);
}

#[test]
fn the_clock_thread_answers_a_wait_and_each_next_one_a_period_later() {
    let mut f = QueueFixture::new(FEATURES);
    let mut ticks = Vec::new();
    for head in [0, 2, 4] {
        f.put(head, &vblank_wait(0), 48);
        f.notify();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while f.used() < ticks.len() as u16 + 1 {
            assert!(std::time::Instant::now() < deadline, "no vblank in 5 s");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let response = f.response(head, 48);
        assert_eq!(u32_at(&response, 0), RESP_OK_VBLANK);
        ticks.push((u64_at(&response, 24), u64_at(&response, 32)));
    }
    for pair in ticks.windows(2) {
        let ((first, first_ns), (second, second_ns)) = (pair[0], pair[1]);
        assert!(second > first, "ticks {ticks:?} go forward");
        // The host time of a tick follows from its number.
        let expected = (second - first) * 1_000_000_000 / 60;
        assert!(
            (second_ns - first_ns).abs_diff(expected) <= 1,
            "ticks {ticks:?} are a whole number of periods apart"
        );
    }
}

#[derive(Default)]
struct Interrupts {
    queues: parking_lot::Mutex<Vec<u16>>,
    config: std::sync::atomic::AtomicU32,
}

impl VirtioInterrupt for Interrupts {
    fn notify_queue(&self, queue: u16) {
        self.queues.lock().push(queue);
    }
    fn notify_config(&self) {
        self.config
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

fn events(gpu: &Gpu) -> u32 {
    let mut word = [0; 4];
    gpu.read_config(0, &mut word);
    u32::from_le_bytes(word)
}

fn command(kind: u32, words: &[u32]) -> Vec<u8> {
    let mut request = vec![0; 24];
    request[..4].copy_from_slice(&kind.to_le_bytes());
    for word in words {
        request.extend_from_slice(&word.to_le_bytes());
    }
    request
}

#[test]
fn a_lost_host_gpu_is_an_event_only_for_a_driver_that_acked_the_bit() {
    let bit = 1u64 << ORDERED_FLIP_FEATURE;
    let irq = Arc::new(Interrupts::default());

    // Linux's driver: no event, no configuration interrupt.
    let mut gpu = Gpu::new("gpu");
    gpu.ack_features(gpu.features() & !bit);
    gpu.state.lock().interrupt = Some(irq.clone());
    gpu.lose_host_gpu("test");
    assert_eq!(events(&gpu), 0);
    assert_eq!(irq.config.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(gpu.host_gpu_lost().as_deref(), Some("test"));

    // vmlab's driver: the event and one interrupt, and a second loss is
    // not a second event.
    let mut gpu = Gpu::new("gpu");
    gpu.ack_features(gpu.features());
    gpu.state.lock().interrupt = Some(irq.clone());
    gpu.lose_host_gpu("test");
    gpu.lose_host_gpu("again");
    assert_eq!(events(&gpu), EVENT_DEVICE_LOST);
    assert_eq!(irq.config.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(gpu.host_gpu_lost().as_deref(), Some("test"));

    // The driver clears it as it clears the display event.
    gpu.write_config(4, &EVENT_DEVICE_LOST.to_le_bytes());
    assert_eq!(events(&gpu), 0);

    // The loss outlives a reset, and the next negotiation of the bit
    // raises the event again.
    gpu.reset();
    assert_eq!(events(&gpu), 0);
    gpu.ack_features(gpu.features() & !bit);
    assert_eq!(events(&gpu), 0);
    gpu.ack_features(gpu.features());
    assert_eq!(events(&gpu), EVENT_DEVICE_LOST);
    assert!(gpu.host_gpu_lost().is_some());
}

#[test]
fn a_lost_host_gpu_refuses_work_but_serves_the_display_and_releases() {
    let mut gpu = Gpu::new("gpu");
    gpu.ack_features(gpu.features());
    let mem = GuestMemory::from_ranges(&[(GuestAddress(0), 4096)]).unwrap();
    let mut s = gpu.state.lock();
    assert!(s.command(&mem, 0, &command(0x101, &[1, 2, 1, 1])).is_ok());
    drop(s);
    gpu.lose_host_gpu("test");

    let mut s = gpu.state.lock();
    for refused in [
        command(0x101, &[2, 2, 1, 1]),
        command(0x103, &[0, 0, 1, 1, 0, 1]),
        command(0x104, &[0, 0, 1, 1, 1, 0]),
        command(0x108, &[0, 0]),
        command(0x200, &[0; 18]),
        command(0x207, &[0, 0]),
        ordered_flip(0, 1, 1),
        present_copy(1, 2, &[[0, 0, 0, 0, 4, 4]]),
    ] {
        assert_eq!(s.command(&mem, 0, &refused), Err(UNSPEC));
    }
    assert_eq!(s.command(&mem, 0, &command(0x100, &[])).unwrap().0, 0x1101);
    assert_eq!(
        s.command(&mem, 0, &command(0x10a, &[0, 0])).unwrap().0,
        0x1104
    );
    // A release still releases.
    assert_eq!(
        s.command(&mem, 0, &command(0x102, &[1, 0])),
        Ok((NODATA, Vec::new()))
    );
    assert!(s.resources.is_empty());
    // The cursor queue has no host GPU to wait for.
    assert!(s.command(&mem, 1, &command(0x301, &[0; 8])).is_ok());
}

#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires an owner-selected DRM render node"
)]
fn a_fenced_release_after_a_loss_is_still_ok() {
    let Some(node) = std::env::var_os("VMLAB_HV_TEST_RENDER_NODE") else {
        eprintln!("SKIP: set VMLAB_HV_TEST_RENDER_NODE to exercise the host renderer");
        return;
    };
    let gpu = Gpu::new("gpu");
    gpu.enable_3d(
        GpuMode::Virgl,
        node.into(),
        Arc::new(renderer::tests::TestMapper),
    )
    .unwrap();
    let features = gpu.features();
    let mut f = QueueFixture::with_gpu(gpu, features);
    f.put(0, &command(0x101, &[1, 2, 1, 1]), 24);
    f.notify();
    assert_eq!(f.used_entry(0), (0, 24));
    assert_eq!(f.response(0, 4), NODATA.to_le_bytes());

    f.gpu.lose_host_gpu("test");
    for (slot, (mut request, expected)) in [
        (command(0x102, &[1, 0]), NODATA),
        (command(0x100, &[]), 0x1101),
        (command(0x10a, &[0, 0]), 0x1104),
        (command(0x101, &[2, 2, 1, 1]), UNSPEC),
    ]
    .into_iter()
    .enumerate()
    {
        let head = 2 * (slot as u16 + 1);
        request[4..8].copy_from_slice(&1u32.to_le_bytes());
        request[8..16].copy_from_slice(&u64::from(head).to_le_bytes());
        f.put(head, &request, 2048);
        f.notify();
        assert_eq!(f.used(), head / 2 + 1);
        let response = f.response(head, 24);
        assert_eq!(
            &response[..4],
            &expected.to_le_bytes(),
            "command {:?}",
            &request[..4]
        );
        assert_eq!(&response[4..], &request[4..24]);
    }
}

#[test]
fn a_lost_host_gpu_answers_every_fence_the_device_holds() {
    let gpu = Gpu::new("gpu");
    let mem = GuestMemory::from_ranges(&[(GuestAddress(0), 4096)]).unwrap();
    let mut queue = Queue::new(16).unwrap();
    queue.try_set_size(16).unwrap();
    queue.try_set_desc_table_address(GuestAddress(0)).unwrap();
    queue
        .try_set_avail_ring_address(GuestAddress(0x400))
        .unwrap();
    queue
        .try_set_used_ring_address(GuestAddress(0x800))
        .unwrap();
    queue.set_ready(true);
    let irq = Arc::new(Interrupts::default());
    {
        let mut s = gpu.state.lock();
        s.mem = Some(mem.clone());
        s.interrupt = Some(irq.clone());
        s.queues = vec![queue, Queue::new(16).unwrap()];
        for head in [3, 5] {
            s.fences.push(PendingFence {
                queue: 0,
                head,
                len: 24,
                flags: 3,
                id: u64::from(head),
                ctx: 1,
                ring: 0,
            });
        }
    }
    gpu.lose_host_gpu("test");

    assert!(gpu.state.lock().fences.is_empty());
    // The used ring holds both heads, in order, and the guest was told once.
    let used = |at: u64| mem.read_obj::<u32>(GuestAddress(0x800 + at)).unwrap();
    assert_eq!(used(0) >> 16, 2);
    assert_eq!((used(4), used(12)), (3, 5));
    assert_eq!(irq.queues.lock().as_slice(), [0]);
}

/// A reset whose render worker exits late, and one whose worker does not
/// exit: the status reads zero only once the worker has gone, so that the
/// guest frees nothing a worker can still use (`teardown.rs`).
#[test]
fn a_reset_is_acknowledged_only_after_the_render_workers_have_exited() {
    use crate::PciDevice;
    use crate::virtio::pci::VirtioPciDevice;
    use crate::virtio::pci::device_status::DEVICE_NEEDS_RESET;
    use std::time::{Duration, Instant};
    use teardown::tests::{proc_entry, scratch};

    let proc = scratch("gpu-reset");
    let gpu = Gpu::new("gpu");
    let mem = GuestMemory::from_ranges(&[(GuestAddress(0), 1 << 20)]).unwrap();
    let mut pci = VirtioPciDevice::new("pci", Box::new(gpu.clone()), mem, None, None);
    let status = |pci: &mut VirtioPciDevice| {
        let mut byte = [0];
        pci.bar_read(4, 0x14, &mut byte);
        byte[0]
    };
    let worker = |patience| {
        // The render server 10 and its worker 20, of one guest context.
        proc_entry(&proc, 10, 'S', 1, 100);
        proc_entry(&proc, 20, 'S', 10, 200);
        let mut workers = teardown::Workers::at(&proc, patience);
        workers.note(&[10]);
        gpu.state.lock().workers = workers;
    };

    // The worker exits while the reset waits: the reset is acknowledged.
    worker(Duration::from_secs(5));
    pci.bar_write(4, 0x14, &[1]);
    let late = proc.clone();
    let exit = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        std::fs::remove_dir_all(late.join("20")).unwrap();
    });
    let start = Instant::now();
    pci.bar_write(4, 0x14, &[0]);
    assert!(start.elapsed() >= Duration::from_millis(50));
    assert_eq!(status(&mut pci), 0);
    exit.join().unwrap();

    // The worker does not exit in time: the status says the reset failed,
    // and the driver cannot start the device again.
    worker(Duration::from_millis(20));
    pci.bar_write(4, 0x14, &[1]);
    pci.bar_write(4, 0x14, &[0]);
    assert_eq!(status(&mut pci), DEVICE_NEEDS_RESET);
    pci.bar_write(4, 0x14, &[1]);
    assert_eq!(status(&mut pci), DEVICE_NEEDS_RESET);
    assert!(gpu.state.lock().unsettled);

    // It exits later: the next read finishes the reset.
    proc_entry(&proc, 20, 'Z', 10, 200);
    assert_eq!(status(&mut pci), 0);
    assert!(!gpu.state.lock().unsettled);
    pci.bar_write(4, 0x14, &[1]);
    assert_eq!(status(&mut pci), 1);
    std::fs::remove_dir_all(&proc).unwrap();
}

fn ctx_create(ctx: u32) -> Vec<u8> {
    // The header, then the name length, the context type and a 64-byte name.
    let mut request = command(CMD_CTX_CREATE, &[0, 0]);
    request[16..20].copy_from_slice(&ctx.to_le_bytes());
    request.resize(96, 0);
    request
}

/// A device whose slow part of a context create waits for a word from the
/// test, and answers with it.
fn slow_fixture() -> (QueueFixture, std::sync::mpsc::Sender<Answer>) {
    let f = QueueFixture::new(FEATURES);
    // The slow part stands in for a renderer, whose device offers VIRGL.
    f.gpu.state.lock().acked |= F_VIRGL;
    let (answer, answers) = std::sync::mpsc::channel();
    let answers = parking_lot::Mutex::new(answers);
    f.gpu.state.lock().slow = Some(Arc::new(move |_| answers.lock().recv().unwrap()));
    (f, answer)
}

fn wait_for(what: &str, done: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !done() {
        assert!(std::time::Instant::now() < deadline, "{what}");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// Card #912: a context create took 5 to 17 ms on the vCPU thread that
/// kicked the queue, most of it the look for its render worker, and the
/// guest answered its sound card's period interrupt too late meanwhile.
#[test]
fn a_context_create_leaves_the_kicking_thread_and_holds_the_commands_behind_it() {
    let (mut f, answer) = slow_fixture();
    f.put(0, &ctx_create(1), 24);
    f.put(2, &display_info(), 408);
    // The kick returns while the context is still being made.
    f.notify();
    assert_eq!(f.used(), 0);
    assert!(f.gpu.state.lock().deferred.is_some());
    assert_eq!(f.response(0, 24), vec![0xee; 24]);

    // A later kick does not pass the create either: the queue keeps its order.
    f.put(4, &display_info(), 408);
    f.notify();
    assert_eq!(f.used(), 0);
    assert!(f.interrupt.0.lock().is_empty());

    answer.send(Ok((NODATA, Vec::new()))).unwrap();
    wait_for(
        "the create and both commands behind it are answered",
        || f.used() == 3 && f.gpu.state.lock().deferred.is_none(),
    );
    assert_eq!(f.used_entry(0), (0, 24));
    assert_eq!(u32_at(&f.response(0, 24), 0), NODATA);
    assert_eq!(f.used_entry(1).0, 2);
    assert_eq!(u32_at(&f.response(2, 24), 0), 0x1101);
    assert_eq!(f.used_entry(2).0, 4);
    assert!(!f.interrupt.0.lock().is_empty(), "the guest is interrupted");

    // The queue is served on the kick again.
    f.put(6, &display_info(), 408);
    f.notify();
    assert_eq!(f.used(), 4);
}

/// A guest makes two contexts for one process, one behind the other.
#[test]
fn context_creates_in_a_row_are_answered_in_order() {
    let (mut f, answer) = slow_fixture();
    f.put(0, &ctx_create(1), 24);
    f.put(2, &ctx_create(2), 24);
    f.put(4, &display_info(), 408);
    f.notify();
    assert_eq!(f.used(), 0);
    answer.send(Ok((NODATA, Vec::new()))).unwrap();
    wait_for("the first create is answered", || f.used() == 1);
    // The second holds the queue now, on the same thread.
    assert!(f.gpu.state.lock().deferred.is_some());
    assert_eq!(f.response(2, 24), vec![0xee; 24]);
    // The renderer refuses it: the guest gets the error and the queue goes on.
    answer.send(Err(INVALID)).unwrap();
    wait_for(
        "the second create and the command behind it are answered",
        || f.used() == 3 && f.gpu.state.lock().deferred.is_none(),
    );
    assert_eq!([f.used_entry(0), f.used_entry(1)], [(0, 24), (2, 24)]);
    assert_eq!(u32_at(&f.response(0, 24), 0), NODATA);
    assert_eq!(u32_at(&f.response(2, 24), 0), INVALID);
    assert_eq!(f.used_entry(2).0, 4);
}

/// A create with a context type the driver has not negotiated is refused
/// at once: it is not deferred past the feature gate.
#[test]
fn a_create_without_its_negotiated_feature_is_not_deferred() {
    let (mut f, answer) = slow_fixture();
    let mut venus = ctx_create(1);
    venus[28..32].copy_from_slice(&4u32.to_le_bytes());
    f.put(0, &venus, 24);
    f.notify();
    assert!(f.gpu.state.lock().deferred.is_none());
    assert_eq!(f.used(), 1);
    assert_eq!(u32_at(&f.response(0, 24), 0), INVALID);

    // With CONTEXT_INIT acked the same create goes to the renderer.
    f.gpu.state.lock().acked |= F_CONTEXT_INIT;
    f.put(2, &venus, 24);
    f.notify();
    assert!(f.gpu.state.lock().deferred.is_some());
    answer.send(Ok((NODATA, Vec::new()))).unwrap();
    wait_for("the create is answered", || f.used() == 2);
    assert_eq!(u32_at(&f.response(2, 24), 0), NODATA);
}

/// A fenced create carries its fence header back, as an answer made on the
/// kicking thread does.
#[test]
fn a_deferred_create_answers_with_its_fence_header() {
    let (mut f, answer) = slow_fixture();
    let mut request = ctx_create(3);
    request[4..8].copy_from_slice(&1u32.to_le_bytes());
    request[8..16].copy_from_slice(&0x1122_3344_5566_7788u64.to_le_bytes());
    f.put(0, &request, 24);
    f.notify();
    answer.send(Ok((NODATA, Vec::new()))).unwrap();
    wait_for("the create is answered", || f.used() == 1);
    let response = f.response(0, 24);
    assert_eq!(u32_at(&response, 0), NODATA);
    assert_eq!(response[4..24], request[4..24]);
}

/// A reset waits for the renderer's part of the command, so that it cannot
/// land in a renderer the reset has emptied, and drops its answer with the
/// queue.
#[test]
fn a_reset_waits_for_a_deferred_create_and_drops_its_answer() {
    let (mut f, answer) = slow_fixture();
    f.put(0, &ctx_create(1), 24);
    f.notify();
    assert!(f.gpu.state.lock().deferred.is_some());
    let landed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let sender = {
        let landed = landed.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(50));
            landed.store(true, std::sync::atomic::Ordering::SeqCst);
            answer.send(Ok((NODATA, Vec::new()))).unwrap();
        })
    };
    f.gpu.reset();
    assert!(
        landed.load(std::sync::atomic::Ordering::SeqCst),
        "the reset returned before the command ended"
    );
    sender.join().unwrap();
    assert!(f.gpu.state.lock().deferred.is_none());
    // The thread of the command finds its chain gone.
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert_eq!(f.used(), 0);
    assert_eq!(f.response(0, 24), vec![0xee; 24]);
    assert!(f.interrupt.0.lock().is_empty());
}

/// Only the control queue's context create is deferred: a device without a
/// renderer answers it on the kick, as it answers everything.
#[test]
fn a_device_without_a_renderer_defers_nothing() {
    let mut f = QueueFixture::new(FEATURES);
    f.put(0, &ctx_create(1), 24);
    f.notify();
    assert_eq!(f.used(), 1);
    assert!(f.gpu.state.lock().deferred.is_none());
}

#[test]
fn renderer_commands_need_their_negotiated_feature() {
    // Header (type, flags, fence id, ctx, ring), then the body's first words.
    let request = |kind: u32, flags: u32, body: &[u32]| {
        let mut request = vec![0; 24];
        request[..4].copy_from_slice(&kind.to_le_bytes());
        request[4..8].copy_from_slice(&flags.to_le_bytes());
        for word in body {
            request.extend_from_slice(&word.to_le_bytes());
        }
        request
    };
    // 3D commands need VIRTIO_GPU_F_VIRGL, blob commands RESOURCE_BLOB.
    for kind in 0x200..=0x207 {
        assert!(
            !negotiated(&request(kind, 0, &[]), F_RESOURCE_BLOB),
            "{kind:#x}"
        );
        assert!(negotiated(&request(kind, 0, &[]), F_VIRGL), "{kind:#x}");
    }
    for kind in [0x10c, 0x10d, 0x208, 0x209] {
        assert!(!negotiated(&request(kind, 0, &[]), F_VIRGL), "{kind:#x}");
        assert!(
            negotiated(&request(kind, 0, &[]), F_RESOURCE_BLOB),
            "{kind:#x}"
        );
    }
    // The 2D commands need none.
    for kind in 0x101..=0x109 {
        assert!(negotiated(&request(kind, 0, &[]), 0), "{kind:#x}");
    }
    // A context type and a ring-index fence need CONTEXT_INIT.
    let venus = request(CMD_CTX_CREATE, 0, &[0, 4]);
    assert!(!negotiated(&venus, F_VIRGL));
    assert!(negotiated(&venus, F_VIRGL | F_CONTEXT_INIT));
    assert!(negotiated(&request(CMD_CTX_CREATE, 0, &[0, 0]), F_VIRGL));
    let ring = request(0x207, 3, &[]);
    assert!(!negotiated(&ring, F_VIRGL));
    assert!(negotiated(&ring, F_VIRGL | F_CONTEXT_INIT));
    // A plain fence needs nothing more.
    assert!(negotiated(&request(0x207, 1, &[]), F_VIRGL));
    assert!(!negotiated(&request(0x104, 2, &[]), 0));
}
