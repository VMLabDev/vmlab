//! T1 of the sound of macOS (`SOUND.md` section 7): a small driver of ours
//! that writes tables, descriptors and a ramp, as Linux's `apple-admac.c`
//! and m1n1's `admac.py` use the engine, behind stream 2 of a real DART
//! model, on a counter that the test moves. No Apple file.

use std::os::fd::FromRawFd;
use std::sync::atomic::{AtomicU64, Ordering};

use parking_lot::Mutex;
use vm_memory::{Bytes, FileOffset, GuestAddress};

use super::super::dart::{self, Dart, PAGE as DART_PAGE, reg};
use super::*;
use crate::GuestMemory;
use crate::virtio::testing::RecIrq;

const RAM: u64 = 0x8_0000_0000;
const RAM_SIZE: usize = 1 << 20;
const L1: u64 = RAM;
const L2: u64 = RAM + DART_PAGE;
/// The ring buffer of the driver: two bus pages, whose pages of RAM are
/// not next to each other.
const IOVA: u64 = 0x1000_0000;
const PAGES: [u64; 2] = [RAM + 8 * DART_PAGE, RAM + 5 * DART_PAGE];
const STREAM: usize = 2;
/// 2 channels of 32 bits.
const WIDTH: u32 = 0x12;
const FRAME: u64 = 8;
/// The counts of a frame at 48 kHz.
const TICKS: u64 = 500;
const START: u64 = 1_000_000;

struct Rig {
    admac: Admac,
    now: Arc<AtomicU64>,
    ram: GuestMemory,
    dart: Arc<Mutex<Dart>>,
    irq: Arc<RecIrq>,
}

impl Rig {
    fn new() -> Self {
        // SAFETY: memfd_create with a NUL-terminated name; the fd is owned
        // by the File below.
        let fd = unsafe { libc::memfd_create(c"admac-test".as_ptr(), libc::MFD_CLOEXEC) };
        assert!(fd >= 0, "memfd_create: {}", std::io::Error::last_os_error());
        // SAFETY: a fresh fd that nothing else owns.
        let file = unsafe { std::fs::File::from_raw_fd(fd) };
        file.set_len(RAM_SIZE as u64).unwrap();
        let ram = GuestMemory::from_ranges_with_files([(
            GuestAddress(RAM),
            RAM_SIZE,
            Some(FileOffset::new(file, 0)),
        )])
        .unwrap();
        let mut dart = Dart::new("apple/dart-test", ram.clone(), false);
        dart.set_streams_enabled_at_power_on(1 << STREAM);
        dart.write_register(reg::TTBR + 16 * STREAM as u64, dart::ttbr(L1));
        dart.write_register(reg::TCR + 4 * STREAM as u64, dart::TCR_TRANSLATE);
        let dart = Arc::new(Mutex::new(dart));
        let now = Arc::new(AtomicU64::new(START));
        let (clock, read, write) = (now.clone(), dart.clone(), dart.clone());
        let mut admac = Admac::new(
            "apple/admac-test",
            Arc::new(move || clock.load(Ordering::SeqCst)),
            Arc::new(move |iova, bytes: &mut [u8]| read.lock().display_read(STREAM, iova, bytes)),
            Arc::new(move |iova, bytes: &[u8]| write.lock().dma_write(STREAM, iova, bytes)),
        );
        let irq = Arc::new(RecIrq::default());
        admac.set_irq(irq.clone());
        let rig = Self {
            admac,
            now,
            ram,
            dart,
            irq,
        };
        for (index, page) in PAGES.into_iter().enumerate() {
            rig.map(IOVA + index as u64 * DART_PAGE, Some(page));
        }
        // The ramp: each frame holds its number.
        for frame in 0..2 * DART_PAGE / FRAME {
            let at = frame * FRAME;
            let page = PAGES[(at / DART_PAGE) as usize];
            rig.ram
                .write_obj(frame, GuestAddress(page + at % DART_PAGE))
                .unwrap();
        }
        rig
    }

    fn map(&self, iova: u64, page: Option<u64>) {
        let (first, second) = dart::indices(iova);
        let put = |table: u64, index: usize, value: u64| {
            self.ram
                .write_obj(value.to_le(), GuestAddress(table + 8 * index as u64))
                .unwrap();
        };
        put(L1, first, dart::pte(L2));
        put(L2, second, page.map_or(0, dart::pte));
        let mut dart = self.dart.lock();
        dart.write_register(reg::STREAM_SELECT, 1 << STREAM);
        dart.write_register(reg::STREAM_COMMAND, dart::COMMAND_INVALIDATE);
    }

    fn read(&mut self, offset: u64) -> u32 {
        let mut bytes = [0; 4];
        self.admac.read(offset, &mut bytes);
        u32::from_le_bytes(bytes)
    }

    fn write(&mut self, offset: u64, value: u32) {
        self.admac.write(offset, &value.to_le_bytes());
    }

    fn channel(&mut self, channel: usize, offset: u64) -> u32 {
        self.read(CHANNEL + channel as u64 * CHANNEL_STRIDE + offset)
    }

    fn set_channel(&mut self, channel: usize, offset: u64, value: u32) {
        self.write(CHANNEL + channel as u64 * CHANNEL_STRIDE + offset, value);
    }

    /// The setup of Linux's driver: rings reset, the width, the output.
    fn setup(&mut self, channel: usize) {
        self.set_channel(channel, CHANNEL_CONTROL, CONTROL_RESET_RINGS);
        self.set_channel(channel, CHANNEL_CONTROL, 0);
        self.set_channel(channel, BUS_WIDTH, WIDTH);
        let bits = STATUS_DONE | STATUS_RING_ERROR;
        self.set_channel(channel, STATUS + 4 * OUTPUT as u64, bits);
        self.set_channel(channel, MASK + 4 * OUTPUT as u64, bits);
    }

    fn descriptor(&mut self, channel: usize, address: u64, frames: u64, flags: u32) {
        let base = [TX_DESCRIPTOR, RX_DESCRIPTOR][channel % 2] + 4 * (channel as u64 / 2);
        let length = (frames * FRAME) as u32;
        for word in [address as u32, (address >> 32) as u32, length, flags] {
            self.write(base, word);
        }
    }

    fn report(&mut self, channel: usize) -> (u64, u32) {
        let base = [TX_REPORT, RX_REPORT][channel % 2] + 4 * (channel as u64 / 2);
        let words = [0; 4].map(|_: u32| self.read(base));
        (
            u64::from(words[0]) | u64::from(words[1]) << 32,
            words[3] & FLAG_ID,
        )
    }

    /// Set the time to `frames` after the start.
    fn at(&mut self, frames: u64) {
        self.now.store(START + frames * TICKS, Ordering::SeqCst);
    }

    fn high(&self) -> bool {
        *self.irq.level.lock()
    }

    /// The numbers of `count` frames of the ramp from the position `from`.
    fn sound(&self, channel: usize, from: u64, count: usize) -> (Vec<u64>, usize) {
        let mut bytes = vec![0xff; count * FRAME as usize];
        let missing = self.admac.read_sound(channel, from * FRAME, &mut bytes);
        let frames = bytes
            .chunks(8)
            .map(|b| u64::from_le_bytes(b.try_into().unwrap()));
        (frames.collect(), missing)
    }
}

/// The time in a report: the counts after the start.
fn time(report: (u64, u32)) -> u64 {
    assert_ne!(report.0 & COUNTER_TOP, 0, "the top bit, as in the counter");
    (report.0 & !COUNTER_TOP) - START
}

/// What the driver of macOS waits for after a stop (card #3335).
#[test]
fn a_channel_that_does_not_run_says_so_in_its_control_register() {
    let mut rig = Rig::new();
    for (channel, start, stop) in [(0, TX_EN, TX_EN_CLR), (3, RX_EN, RX_EN_CLR)] {
        rig.setup(channel);
        assert_eq!(rig.channel(channel, CHANNEL_CONTROL), CONTROL_STOPPED);
        rig.write(start, 1 << (channel / 2));
        // The driver writes back what it read.
        rig.set_channel(channel, CHANNEL_CONTROL, CONTROL_STOPPED);
        assert_eq!(rig.channel(channel, CHANNEL_CONTROL), 0);
        rig.write(stop, 1 << (channel / 2));
        assert_eq!(rig.channel(channel, CHANNEL_CONTROL), CONTROL_STOPPED);
    }
}

#[test]
fn a_descriptor_ends_at_its_time_with_a_report_and_an_interrupt() {
    let mut rig = Rig::new();
    rig.setup(0);
    rig.descriptor(0, IOVA, 100, FLAG_NOTIFY | 7);
    rig.descriptor(0, IOVA + 100 * FRAME, 60, 8);
    assert_eq!(rig.admac.poll(), None, "not started");
    rig.write(TX_EN, 1);
    assert_eq!(rig.admac.poll(), Some(START + 100 * TICKS));
    rig.at(30);
    assert_eq!(rig.channel(0, RESIDUE), 70 * FRAME as u32);
    assert!(!rig.high());
    assert_eq!(rig.read(TX_EN), 1);

    // The timer runs 5 frames late: the report has the time of the end.
    rig.at(105);
    assert_eq!(rig.admac.poll(), Some(START + 160 * TICKS));
    assert!(rig.high());
    assert_eq!(rig.read(TX_INTSTATE + 4 * OUTPUT as u64), 1);
    assert_eq!(rig.read(TX_INTSTATE), 0, "its mask is 0");
    assert_eq!(rig.read(RX_INTSTATE + 4 * OUTPUT as u64), 0);
    let report = rig.report(0);
    assert_eq!((time(report), report.1), (100 * TICKS, 7));
    assert_ne!(rig.channel(0, REPORT_RING) & RING_EMPTY, 0);
    assert_eq!(rig.channel(0, RESIDUE), 55 * FRAME as u32);
    rig.set_channel(0, STATUS + 4 * OUTPUT as u64, STATUS_DONE);
    assert!(!rig.high());

    // The second has no NOTIFY: a report, and no interrupt.
    rig.at(200);
    rig.admac.poll();
    assert!(!rig.high());
    let report = rig.report(0);
    assert_eq!((time(report), report.1), (160 * TICKS, 8));
}

#[test]
fn the_ring_holds_four_descriptors_and_an_error_after_that() {
    let mut rig = Rig::new();
    rig.setup(2);
    for id in 0..4 {
        assert_eq!(rig.channel(2, DESCRIPTOR_RING) & RING_FULL, 0);
        rig.descriptor(2, IOVA, 10, FLAG_NOTIFY | id);
    }
    assert_eq!(rig.channel(2, DESCRIPTOR_RING), RING_FULL);
    rig.descriptor(2, IOVA, 10, 9);
    assert_eq!(
        rig.channel(2, DESCRIPTOR_RING),
        RING_FULL | RING_ERROR | 1 << RING_COUNT_SHIFT
    );
    assert!(rig.high(), "the error is in the mask of the driver");
    rig.set_channel(2, DESCRIPTOR_RING, RING_ERROR);
    assert!(!rig.high());

    rig.write(TX_EN, 1 << 1);
    rig.at(40);
    let ends = [0; 4].map(|_| rig.report(2));
    for (index, report) in ends.into_iter().enumerate() {
        assert_eq!(report.1, index as u32);
        assert_eq!(time(report), (index as u64 + 1) * 10 * TICKS);
    }
    let ring = rig.channel(2, DESCRIPTOR_RING);
    assert_ne!(ring & RING_EMPTY, 0);
    assert_ne!(rig.channel(2, STATUS) & STATUS_DESCRIPTORS_EMPTY, 0);

    // The position stood still until there is something to play again.
    rig.at(100);
    rig.descriptor(2, IOVA, 10, 5);
    rig.at(105);
    assert_eq!(rig.admac.position(2), (45 * FRAME, true));
    rig.at(110);
    assert_eq!(time(rig.report(2)), 110 * TICKS);
}

#[test]
fn a_report_too_many_is_lost_and_the_sound_goes_on() {
    let mut rig = Rig::new();
    rig.setup(0);
    rig.write(TX_EN, 1);
    for id in 0..5 {
        rig.descriptor(0, IOVA, 10, id);
        rig.at((u64::from(id) + 1) * 10);
        rig.admac.poll();
    }
    let ring = rig.channel(0, REPORT_RING);
    assert_ne!(ring & RING_FULL, 0);
    assert_ne!(ring & RING_ERROR, 0);
    assert_ne!(rig.channel(0, STATUS) & STATUS_REPORTS_FULL, 0);
    assert_eq!([0; 4].map(|_| rig.report(0).1), [0, 1, 2, 3]);
    assert_eq!(rig.admac.position(0).0, 50 * FRAME);
}

#[test]
fn the_ramp_comes_back_over_a_page_border_and_the_wrap() {
    let mut rig = Rig::new();
    rig.setup(0);
    // A ring buffer of two pages in three descriptors, played twice.
    let whole = 2 * DART_PAGE / FRAME;
    let parts = [(0, 1500), (1500, 1500), (3000, whole - 3000)];
    rig.write(TX_EN, 1);
    let mut end = 0;
    for (first, frames) in parts.into_iter().chain(parts) {
        rig.descriptor(0, IOVA + first * FRAME, frames, FLAG_NOTIFY);
        end += frames;
        rig.at(end);
        rig.admac.poll();
        rig.report(0);
    }
    assert_eq!(rig.admac.position(0).0, 2 * whole * FRAME);
    let ramp = |from: u64, count: u64| (from..from + count).map(|n| n % whole).collect::<Vec<_>>();
    // Over the border of the pages, over the wrap, and all of it at once.
    for (from, count) in [(2040, 20), (whole - 100, 256), (0, 2 * whole)] {
        assert_eq!(rig.sound(0, from, count as usize), (ramp(from, count), 0));
    }
    // Past the position there is no sound yet.
    let (frames, missing) = rig.sound(0, 2 * whole - 2, 4);
    assert_eq!(frames, [whole - 2, whole - 1, 0, 0]);
    assert_eq!(missing, 2 * FRAME as usize);
}

#[test]
fn a_stop_in_the_middle_keeps_the_rest_and_a_reset_drops_it() {
    let mut rig = Rig::new();
    rig.setup(0);
    rig.descriptor(0, IOVA, 100, FLAG_NOTIFY);
    rig.write(TX_EN, 1);
    rig.at(40);
    rig.write(TX_EN_CLR, 1);
    assert_eq!(rig.read(TX_EN), 0);
    rig.at(500);
    assert_eq!(rig.admac.poll(), None);
    assert_eq!(rig.channel(0, RESIDUE), 60 * FRAME as u32);
    assert_eq!(rig.admac.position(0), (40 * FRAME, false));
    assert_eq!(rig.sound(0, 30, 10).0, (30..40).collect::<Vec<_>>());

    // Linux resumes with the enable bit alone.
    rig.write(TX_EN, 1);
    rig.at(560);
    assert_eq!(time(rig.report(0)), 560 * TICKS);

    rig.descriptor(0, IOVA, 100, 0);
    rig.at(570);
    rig.write(TX_EN_CLR, 1);
    rig.set_channel(0, CHANNEL_CONTROL, CONTROL_RESET_RINGS);
    rig.set_channel(0, CHANNEL_CONTROL, 0);
    assert_eq!(rig.channel(0, DESCRIPTOR_RING) & 0xffff, RING_EMPTY);
    assert_eq!(rig.channel(0, RESIDUE), 0);
}

#[test]
fn a_new_sound_after_a_stop_and_a_reset_follows_the_part_that_was_played() {
    let mut rig = Rig::new();
    rig.setup(0);
    rig.descriptor(0, IOVA, 100, FLAG_NOTIFY);
    rig.write(TX_EN, 1);
    rig.at(40);
    rig.write(TX_EN_CLR, 1);
    rig.set_channel(0, CHANNEL_CONTROL, CONTROL_RESET_RINGS);
    rig.set_channel(0, CHANNEL_CONTROL, 0);
    assert_eq!(rig.sound(0, 0, 40), ((0..40).collect(), 0));

    // It starts at the position 40, inside the range of the old descriptor.
    rig.descriptor(0, IOVA + 200 * FRAME, 100, FLAG_NOTIFY);
    rig.at(500);
    rig.write(TX_EN, 1);
    rig.at(550);
    assert_eq!(rig.admac.position(0), (90 * FRAME, true));
    assert_eq!(rig.sound(0, 40, 50), ((200..250).collect(), 0));
    rig.at(600);
    assert_eq!(time(rig.report(0)), 600 * TICKS);
    let both = (0..40).chain(200..300).collect();
    assert_eq!(rig.sound(0, 0, 140), (both, 0));
}

#[test]
fn a_page_that_is_not_mapped_is_silence_and_no_error_of_the_dart() {
    let mut rig = Rig::new();
    rig.setup(0);
    rig.descriptor(0, IOVA + DART_PAGE - 4 * FRAME, 8, FLAG_NOTIFY);
    rig.map(IOVA + DART_PAGE, None);
    rig.write(TX_EN, 1);
    rig.at(8);
    assert_eq!(time(rig.report(0)), 8 * TICKS, "the position goes on");
    let first = DART_PAGE / FRAME - 4;
    let (frames, missing) = rig.sound(0, 0, 8);
    assert_eq!(frames, [first, first + 1, first + 2, first + 3, 0, 0, 0, 0]);
    assert_eq!(missing, 4 * FRAME as usize);
    assert_eq!(rig.dart.lock().read_register(reg::ERROR), 0);
}

#[test]
fn a_record_channel_writes_silence_into_its_buffer_and_nothing_past_it() {
    let mut rig = Rig::new();
    rig.setup(1);
    rig.descriptor(1, IOVA + 10 * FRAME, 20, FLAG_NOTIFY | 3);
    rig.write(RX_EN, 1);
    rig.at(15);
    rig.admac.poll();
    let frame = |rig: &Rig, n: u64| -> u64 {
        rig.ram
            .read_obj(GuestAddress(PAGES[0] + n * FRAME))
            .unwrap()
    };
    assert_eq!([frame(&rig, 24), frame(&rig, 25)], [0, 25]);
    rig.at(20);
    assert_eq!(rig.read(RX_INTSTATE + 4 * OUTPUT as u64), 1);
    assert_eq!(rig.report(1).1, 3);
    assert_eq!(
        [frame(&rig, 9), frame(&rig, 29), frame(&rig, 30)],
        [9, 0, 30]
    );
}

#[test]
fn a_change_of_the_rate_moves_no_position() {
    let mut rig = Rig::new();
    rig.setup(0);
    rig.descriptor(0, IOVA, 48_000, FLAG_NOTIFY);
    rig.write(TX_EN, 1);
    rig.at(24_000);
    rig.admac.set_rate(0, DEFAULT_RATE + DEFAULT_RATE / 5000);
    assert_eq!(rig.admac.position(0).0, 24_000 * FRAME);
    // 200 ppm fast: 24,000 frames take 24,000 / 1.0002 frames of time.
    let end = rig.admac.poll().unwrap() - START;
    assert_eq!(end, 24_000 * TICKS + (24_000 * TICKS * 5000).div_ceil(5001));
    // The report has that time, and not a count less.
    rig.now.store(START + end - 1, Ordering::SeqCst);
    assert_ne!(rig.channel(0, REPORT_RING) & RING_EMPTY, 0);
    rig.at(48_000);
    assert_eq!(time(rig.report(0)), end);
    rig.admac.set_rate(0, 0);
    assert_eq!(rig.admac.state.channels[0].rate, DEFAULT_RATE + 9600);
}

#[test]
fn a_repeated_descriptor_plays_until_the_rings_are_reset() {
    let mut rig = Rig::new();
    rig.setup(0);
    rig.descriptor(0, IOVA, 10, FLAG_REPEAT | 1);
    rig.write(TX_EN, 1);
    rig.at(35);
    assert_eq!(rig.channel(0, RESIDUE), 5 * FRAME as u32);
    assert_eq!([0; 3].map(|_| time(rig.report(0)) / TICKS), [10, 20, 30]);
    assert_eq!(rig.sound(0, 25, 10).0, [5, 6, 7, 8, 9, 0, 1, 2, 3, 4]);
    rig.set_channel(0, CHANNEL_CONTROL, CONTROL_RESET_RINGS);
    assert_eq!(rig.admac.poll(), None);
    // One of no bytes ends, and the position with it.
    rig.descriptor(0, IOVA, 0, FLAG_REPEAT);
    rig.at(40);
    rig.admac.poll();
    assert_ne!(rig.channel(0, DESCRIPTOR_RING) & RING_EMPTY, 0);
}

#[test]
fn the_counter_has_its_top_bit_and_reads_as_one_of_64_bits() {
    let mut rig = Rig::new();
    rig.now.store(0x12_3456_789a, Ordering::SeqCst);
    assert_eq!(rig.read(COUNTER_LOW), 0x3456_789a);
    assert_eq!(rig.read(COUNTER_HIGH), 0x8000_0012);
    let mut bytes = [0; 8];
    rig.admac.read(COUNTER_LOW, &mut bytes);
    assert_eq!(u64::from_le_bytes(bytes), COUNTER_TOP | 0x12_3456_789a);
}

#[test]
fn a_saved_state_goes_on_and_a_wrong_one_is_refused() {
    let mut rig = Rig::new();
    rig.setup(0);
    rig.descriptor(0, IOVA, 100, FLAG_NOTIFY | 1);
    rig.descriptor(0, IOVA + 100 * FRAME, 100, FLAG_NOTIFY | 2);
    rig.write(TX_DESCRIPTOR, 5);
    rig.write(TX_EN, 1);
    rig.at(150);
    rig.admac.poll();
    let saved = rig.admac.save_state().unwrap();

    let mut other = Rig::new();
    other.at(150);
    other.admac.restore_state(&saved).unwrap();
    assert!(other.high());
    assert_eq!(other.admac.save_state().unwrap(), saved);
    assert_eq!(other.channel(0, RESIDUE), 50 * FRAME as u32);
    assert_eq!(other.sound(0, 90, 20).0, (90..110).collect::<Vec<_>>());
    other.at(200);
    assert_eq!([other.report(0).1, other.report(0).1], [1, 2]);

    let mut state: State = serde_json::from_slice(&saved).unwrap();
    state.channels[0].done = 1000;
    let wrong = serde_json::to_vec(&state).unwrap();
    assert!(other.admac.restore_state(&wrong).is_err());
    state.channels.pop();
    let wrong = serde_json::to_vec(&state).unwrap();
    assert!(other.admac.restore_state(&wrong).is_err());

    other.admac.reset().unwrap();
    assert!(!other.high());
    assert_eq!(other.admac.position(0), (0, false));
}
