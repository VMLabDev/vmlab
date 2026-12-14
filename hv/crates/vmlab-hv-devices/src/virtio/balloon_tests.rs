//! virtio-balloon on made-up queues: inflate and deflate against the
//! resident size of both RAM backings, a reported free block, the stats
//! buffer and the snapshot section.

use std::os::fd::FromRawFd;
use std::sync::Arc;

use parking_lot::Mutex;
use virtio_queue::{Queue, QueueT};
use vm_memory::{
    ByteValued, Bytes, FileOffset, GuestAddress, GuestMemoryBackend, Le16, Le32, Le64,
};

use super::*;
use crate::{GuestMemory, Snapshot, VirtioDevice, VirtioInterrupt};

/// RAM of the made-up machine: 8 MiB from address 0.
const RAM: usize = 8 << 20;
/// Where the pages under test start: 2 MiB, aligned to a huge page.
const DATA: u64 = 2 << 20;
/// Pages under test.
const PAGES: u64 = 64;
/// Where a queue's frame-number arrays and stats buffers go.
const BUFFERS: u64 = 0x8_0000;

#[derive(Default)]
struct RecInterrupt {
    queues: Mutex<Vec<u16>>,
    config: Mutex<u32>,
}

impl VirtioInterrupt for RecInterrupt {
    fn notify_queue(&self, queue: u16) {
        self.queues.lock().push(queue);
    }
    fn notify_config(&self) {
        *self.config.lock() += 1;
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Desc {
    addr: Le64,
    len: Le32,
    flags: Le16,
    next: Le16,
}

// SAFETY: four fixed-width little-endian fields with no padding.
unsafe impl ByteValued for Desc {}

const WRITE: u16 = 2;

fn anonymous() -> GuestMemory {
    GuestMemory::from_ranges(&[(GuestAddress(0), RAM)]).unwrap()
}

fn memfd() -> GuestMemory {
    // SAFETY: a plain syscall with a NUL-terminated name.
    let fd = unsafe { libc::memfd_create(c"balloon-test".as_ptr(), libc::MFD_CLOEXEC) };
    assert!(fd >= 0, "memfd_create: {}", std::io::Error::last_os_error());
    // SAFETY: the descriptor is new and owned here alone.
    let file = unsafe { std::fs::File::from_raw_fd(fd) };
    file.set_len(RAM as u64).unwrap();
    GuestMemory::from_ranges_with_files([(GuestAddress(0), RAM, Some(FileOffset::new(file, 0)))])
        .unwrap()
}

/// Resident pages of guest RAM in `len` bytes at `gpa`.
fn resident(mem: &GuestMemory, gpa: u64, len: u64) -> usize {
    let host = mem.get_host_address(GuestAddress(gpa)).unwrap();
    let pages = len.div_ceil(4096) as usize;
    let mut vec = vec![0u8; pages];
    // SAFETY: the range is page aligned and inside the region's mapping.
    let rc = unsafe { libc::mincore(host.cast(), len as usize, vec.as_mut_ptr()) };
    assert_eq!(rc, 0, "mincore: {}", std::io::Error::last_os_error());
    vec.iter().filter(|&&b| b & 1 != 0).count()
}

fn touch(mem: &GuestMemory, gpa: u64, pages: u64) {
    for i in 0..pages {
        mem.write_obj(0xa5u8 ^ i as u8, GuestAddress(gpa + i * 4096))
            .unwrap();
    }
}

/// A balloon on `mem` with all four queues, every feature taken.
struct Fixture {
    balloon: Balloon,
    mem: GuestMemory,
    interrupt: Arc<RecInterrupt>,
    avail_idx: [u16; 4],
}

fn ring(index: u16) -> (u64, u64, u64) {
    let base = 0x1_0000 * (u64::from(index) + 1);
    (base, base + 0x1000, base + 0x2000)
}

fn queues(mem: &GuestMemory) -> Vec<Queue> {
    (0..4)
        .map(|i| {
            let (desc, avail, used) = ring(i);
            let mut q = Queue::new(QUEUE_SIZE).unwrap();
            q.set_size(16);
            q.set_desc_table_address(Some(desc as u32), Some(0));
            q.set_avail_ring_address(Some(avail as u32), Some(0));
            q.set_used_ring_address(Some(used as u32), Some(0));
            q.set_ready(true);
            assert!(q.is_valid(mem));
            q
        })
        .collect()
}

impl Fixture {
    fn new(mem: GuestMemory) -> Self {
        let mut balloon = Balloon::new("balloon0", 0);
        balloon.ack_features(balloon.features());
        let interrupt = Arc::new(RecInterrupt::default());
        balloon
            .activate(
                mem.clone(),
                interrupt.clone() as Arc<dyn VirtioInterrupt>,
                queues(&mem),
            )
            .unwrap();
        Self {
            balloon,
            mem,
            interrupt,
            avail_idx: [0; 4],
        }
    }

    /// Put a one-descriptor chain at descriptor `head` of queue `queue` and
    /// kick it.
    fn submit(&mut self, queue: u16, head: u16, addr: u64, len: u32, flags: u16) {
        let (desc, avail, _) = ring(queue);
        let d = Desc {
            addr: Le64::from(addr),
            len: Le32::from(len),
            flags: Le16::from(flags),
            next: Le16::from(0),
        };
        self.mem
            .write_obj(d, GuestAddress(desc + u64::from(head) * 16))
            .unwrap();
        let idx = &mut self.avail_idx[queue as usize];
        self.mem
            .write_obj(
                Le16::from(head),
                GuestAddress(avail + 4 + u64::from(*idx % 16) * 2),
            )
            .unwrap();
        *idx += 1;
        self.mem
            .write_obj(Le16::from(*idx), GuestAddress(avail + 2))
            .unwrap();
        self.balloon.queue_notify(queue);
    }

    /// Queue an array of frame numbers on queue `queue`.
    fn frames(&mut self, queue: u16, pfns: &[u32]) {
        let at = BUFFERS + u64::from(queue) * 0x1000;
        let bytes: Vec<u8> = pfns.iter().flat_map(|p| p.to_le_bytes()).collect();
        self.mem.write_slice(&bytes, GuestAddress(at)).unwrap();
        self.submit(queue, 0, at, bytes.len() as u32, 0);
    }

    fn used_idx(&self, queue: u16) -> u16 {
        let (_, _, used) = ring(queue);
        self.mem
            .read_obj::<Le16>(GuestAddress(used + 2))
            .unwrap()
            .to_native()
    }
}

fn data_pfns() -> Vec<u32> {
    (0..PAGES).map(|i| (DATA / 4096 + i) as u32).collect()
}

fn inflate_and_deflate(mem: GuestMemory) {
    touch(&mem, DATA, PAGES);
    assert_eq!(resident(&mem, DATA, PAGES * 4096), PAGES as usize);
    let mut f = Fixture::new(mem);
    f.frames(0, &data_pfns());
    assert_eq!(f.used_idx(0), 1, "the inflate buffer is used");
    assert_eq!(
        resident(&f.mem, DATA, PAGES * 4096),
        0,
        "inflate lowers RSS"
    );
    assert_eq!(f.balloon.released_bytes(), PAGES * 4096);
    assert_eq!(
        f.mem.read_obj::<u8>(GuestAddress(DATA)).unwrap(),
        0,
        "a released page reads zero"
    );

    f.frames(1, &data_pfns());
    assert_eq!(f.used_idx(1), 1, "the deflate buffer is used");
    // The guest takes its pages back by using them.
    touch(&f.mem, DATA, PAGES);
    assert_eq!(
        resident(&f.mem, DATA, PAGES * 4096),
        PAGES as usize,
        "pages come back after a deflate"
    );
    assert!(f.interrupt.queues.lock().contains(&0));
    assert!(f.interrupt.queues.lock().contains(&1));
}

#[test]
fn inflate_and_deflate_on_anonymous_ram() {
    inflate_and_deflate(anonymous());
}

#[test]
fn inflate_and_deflate_on_memfd_ram() {
    let mem = memfd();
    inflate_and_deflate(mem.clone());
    // The punched hole is gone from the file, not just from this mapping.
    let region = mem.iter().next().unwrap();
    let file = region.file_offset().unwrap().file();
    // SAFETY: `stat` is plain integers, for which zero is a value.
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: fstat on an open descriptor into a struct of its type.
    let rc = unsafe { libc::fstat(std::os::fd::AsRawFd::as_raw_fd(file), &mut stat) };
    assert_eq!(rc, 0);
    assert!(
        (stat.st_blocks as u64) * 512 <= PAGES * 4096 + (1 << 20),
        "the memfd holds {} bytes",
        stat.st_blocks * 512
    );
}

fn reported_block(mem: GuestMemory) {
    let block = 2u64 << 20;
    touch(&mem, DATA, block / 4096);
    assert_eq!(resident(&mem, DATA, block), (block / 4096) as usize);
    let mut f = Fixture::new(mem);
    // A report is a device-writable buffer whose address and length are
    // the free block itself.
    f.submit(3, 0, DATA, block as u32, WRITE);
    assert_eq!(f.used_idx(3), 1, "the report is acknowledged");
    assert!(f.interrupt.queues.lock().contains(&3));
    assert_eq!(
        resident(&f.mem, DATA, block),
        0,
        "the reported block is released"
    );
    assert_eq!(f.balloon.released_bytes(), block);
}

#[test]
fn a_reported_free_block_is_released_on_anonymous_ram() {
    reported_block(anonymous());
}

#[test]
fn a_reported_free_block_is_released_on_memfd_ram() {
    reported_block(memfd());
}

#[test]
fn frames_coalesce_into_runs_and_a_huge_page_is_one_release() {
    assert_eq!(
        page_runs(&[7, 5, 6, 9, 6, 1000]),
        vec![(5, 3), (9, 1), (1000, 1)]
    );
    // 512 frames of one 2 MiB block are one run: one release call, which
    // leaves a transparent huge page whole instead of splitting it.
    let pfns: Vec<u32> = (512..1024).rev().collect();
    assert_eq!(page_runs(&pfns), vec![(512, 512)]);
}

#[test]
fn ranges_outside_ram_or_not_whole_pages_are_left_alone() {
    let mem = anonymous();
    touch(&mem, DATA, 1);
    assert_eq!(release(&mem, DATA + 1, 4096), 0);
    assert_eq!(release(&mem, DATA, 100), 0);
    assert_eq!(release(&mem, RAM as u64, 4096), 0);
    assert_eq!(release(&mem, u64::MAX & !4095, 8192), 0);
    assert_eq!(resident(&mem, DATA, 4096), 1);
    // A range that runs past the end of RAM releases its RAM part only.
    let last = RAM as u64 - 4096;
    touch(&mem, last, 1);
    assert_eq!(release(&mem, last, 8192), 4096);
}

#[test]
fn config_carries_the_target_and_the_drivers_actual() {
    let mut f = Fixture::new(anonymous());
    f.balloon.set_target_pages(300);
    assert_eq!(*f.interrupt.config.lock(), 1, "a new target interrupts");
    f.balloon.set_target_pages(300);
    assert_eq!(*f.interrupt.config.lock(), 1);
    let mut word = [0u8; 4];
    f.balloon.read_config(0, &mut word);
    assert_eq!(u32::from_le_bytes(word), 300);
    // The driver writes `actual`, and only that.
    f.balloon.write_config(0, &7u32.to_le_bytes());
    f.balloon.write_config(4, &120u32.to_le_bytes());
    assert_eq!(f.balloon.target_pages(), 300);
    assert_eq!(f.balloon.actual_pages(), 120);
    f.balloon.read_config(4, &mut word);
    assert_eq!(u32::from_le_bytes(word), 120);
    assert_eq!(f.balloon.config_len(), 8);
}

/// Queue a stats buffer of two statistics on queue 2.
fn queue_stats(f: &mut Fixture, head: u16, free: u64) {
    let mut bytes = Vec::new();
    for (tag, value) in [(4u16, free), (5u16, 1u64 << 30)] {
        bytes.extend_from_slice(&tag.to_le_bytes());
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    let at = BUFFERS + 0x2000 + u64::from(head) * 0x100;
    f.mem.write_slice(&bytes, GuestAddress(at)).unwrap();
    f.submit(2, head, at, bytes.len() as u32, 0);
}

#[test]
fn the_stats_buffer_is_held_until_asked_for() {
    let mut f = Fixture::new(anonymous());
    queue_stats(&mut f, 0, 4096);
    assert_eq!(f.balloon.stats(), &[(4, 4096), (5, 1 << 30)]);
    assert_eq!(f.used_idx(2), 0, "the device holds the buffer");
    assert!(f.balloon.request_stats());
    assert_eq!(f.used_idx(2), 1);
    assert!(
        !f.balloon.request_stats(),
        "nothing held after the hand back"
    );
    queue_stats(&mut f, 1, 8192);
    assert_eq!(f.balloon.stats()[0], (4, 8192));
}

#[test]
fn device_state_round_trips_through_a_snapshot() {
    let mut f = Fixture::new(anonymous());
    f.balloon.set_target_pages(1234);
    f.balloon.write_config(4, &56u32.to_le_bytes());
    f.frames(0, &data_pfns());
    queue_stats(&mut f, 3, 777);
    let state = f.balloon.save_state().unwrap();

    // A fresh device restored before activation, as the transport does it.
    let mut restored = Balloon::new("balloon0", 0);
    restored.restore_state(&state).unwrap();
    assert_eq!(restored.target_pages(), 1234);
    assert_eq!(restored.actual_pages(), 56);
    assert_eq!(restored.stats(), f.balloon.stats());
    let interrupt = Arc::new(RecInterrupt::default());
    restored
        .activate(
            f.mem.clone(),
            interrupt as Arc<dyn VirtioInterrupt>,
            queues(&f.mem),
        )
        .unwrap();
    assert_eq!(restored.save_state().unwrap(), state);

    // The held stats buffer survived: handing it back uses head 3.
    assert!(restored.request_stats());
    let (_, _, used) = ring(2);
    let id = f
        .mem
        .read_obj::<Le32>(GuestAddress(used + 4))
        .unwrap()
        .to_native();
    assert_eq!(id, 3);

    // The ring positions survived: the next inflate is the second buffer.
    f.balloon = restored;
    f.frames(0, &data_pfns());
    assert_eq!(f.used_idx(0), 2);

    assert!(
        Balloon::new("balloon0", 0)
            .restore_state(&state[..10])
            .is_err()
    );
    let mut longer = state.clone();
    longer.push(0);
    assert!(Balloon::new("balloon0", 0).restore_state(&longer).is_err());
}

#[test]
fn queue_indices_follow_the_features_the_driver_took() {
    // Without the stats queue the reporting queue is index 2.
    let mem = anonymous();
    touch(&mem, DATA, 512);
    let mut balloon = Balloon::new("balloon0", 0);
    balloon.ack_features(F_REPORTING);
    balloon
        .activate(
            mem.clone(),
            Arc::new(RecInterrupt::default()) as Arc<dyn VirtioInterrupt>,
            queues(&mem),
        )
        .unwrap();
    let mut f = Fixture {
        balloon,
        mem,
        interrupt: Arc::new(RecInterrupt::default()),
        avail_idx: [0; 4],
    };
    f.submit(2, 0, DATA, 2 << 20, WRITE);
    assert_eq!(f.used_idx(2), 1);
    assert_eq!(resident(&f.mem, DATA, 2 << 20), 0);
    // And queue 3 is no queue at all.
    f.submit(3, 0, DATA, 4096, WRITE);
    assert_eq!(f.used_idx(3), 0);
}

#[test]
fn reset_drops_the_drivers_state_but_keeps_the_target() {
    let mut f = Fixture::new(anonymous());
    f.balloon.set_target_pages(10);
    f.balloon.write_config(4, &10u32.to_le_bytes());
    queue_stats(&mut f, 0, 1);
    f.balloon.reset();
    assert_eq!(f.balloon.actual_pages(), 0);
    assert_eq!(f.balloon.target_pages(), 10);
    assert!(!f.balloon.request_stats());
}
