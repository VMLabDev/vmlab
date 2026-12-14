//! virtio-balloon (VIRTIO 1.2 §5.5): the inflate and deflate queues, the
//! statistics queue and free page reporting, on the KVM machines (q35, pc,
//! microvm) only.
//!
//! The device hands guest RAM back to the host in two ways. A page the
//! driver puts in the balloon (inflate) and a free block it reports (free
//! page reporting) are both released at once: an anonymous region drops its
//! pages with `MADV_DONTNEED`, a region mapped from a memfd punches them
//! out of the file with `fallocate(PUNCH_HOLE)`, so every other mapping of
//! the memfd (the A20 aliases of pc, a vhost-user backend) reads zeros too
//! and the host holds no page for them. The guest gets a page back by
//! touching it, after a deflate or when it allocates a reported block: the
//! kernel then maps a fresh zero page, so a deflate itself does nothing.
//!
//! A reported block is released with one call for the whole block, and an
//! inflate releases each run of consecutive page frames with one call: a
//! 2 MiB block that the guest reports leaves its transparent huge page
//! whole instead of splitting it into small pages (the memory spike, R4).
//!
//! Only RAM is released. A region whose device writes are discarded (the
//! write-protected PAM banks of q35, `WriteDiscard::discards`) is firmware
//! shadow, not RAM, and a page there is left alone, as is any range that is
//! not whole pages inside one region.
//!
//! The device never offers `VIRTIO_BALLOON_F_MUST_TELL_HOST` or
//! `VIRTIO_BALLOON_F_DEFLATE_ON_OOM`: the driver takes pages out of the
//! balloon without asking, and an inflated page lowers the guest's
//! `MemTotal`.
//!
//! The target (`num_pages`) is set from the machine description at build
//! and by [`Balloon::set_target_pages`]; a change raises a configuration
//! interrupt. The statistics buffer the driver queues is held, as the
//! specification asks, until [`Balloon::request_stats`] hands it back.

use std::os::fd::AsRawFd;
use std::sync::Arc;

use virtio_queue::{Queue, QueueT};
use vm_memory::bitmap::Bitmap;
use vm_memory::{Bytes, GuestAddress, GuestMemoryBackend, GuestMemoryRegion};

use crate::{DeviceError, GuestMemory, Snapshot, VirtioDevice, VirtioInterrupt};

/// The virtio device id of a memory balloon.
pub const VIRTIO_ID_BALLOON: u32 = 5;

/// `VIRTIO_BALLOON_F_STATS_VQ`: the statistics queue.
pub const F_STATS_VQ: u64 = 1 << 1;
/// `VIRTIO_BALLOON_F_REPORTING`: the free page reporting queue.
pub const F_REPORTING: u64 = 1 << 5;
/// `VIRTIO_F_EVENT_IDX`.
const F_RING_EVENT_IDX: u64 = 1 << 29;

/// The page size of the balloon's page frame numbers
/// (`VIRTIO_BALLOON_PFN_SHIFT` is 12), whatever the host's.
pub const BALLOON_PAGE: u64 = 4096;

/// The queue size the device offers for each queue.
const QUEUE_SIZE: u16 = 128;

/// Bytes of device configuration: `num_pages` and `actual`.
const CONFIG_LEN: usize = 8;

/// The bytes of one chain the device reads at most. The Linux driver
/// queues at most 256 frame numbers per buffer; a chain far longer than
/// that is the guest's to waste and stops being read here.
const MAX_CHAIN_BYTES: u64 = 1 << 20;

/// One statistic of the statistics queue (`struct virtio_balloon_stat`).
const STAT_BYTES: usize = 10;

const SNAPSHOT_MAGIC: u32 = 0x4e4f_4c42; // "BLON"
const SNAPSHOT_VERSION: u8 = 1;
const QUEUE_STATE_BYTES: usize = 34;

/// What one of the device's queues carries. Which index a queue has
/// depends on the features the driver took: the statistics and the
/// reporting queue exist only with theirs, and the ones that exist are
/// numbered in this order (VIRTIO 1.2 §5.5.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Inflate,
    Deflate,
    Stats,
    Reporting,
}

/// The memory statistics the driver last gave, by tag
/// (`VIRTIO_BALLOON_S_*`).
pub type BalloonStats = Vec<(u16, u64)>;

/// The virtio-balloon device.
pub struct Balloon {
    id: String,
    queue_sizes: [u16; 4],
    features: u64,
    acked_features: u64,
    /// `num_pages`: the pages the host asks the balloon to hold.
    num_pages: u32,
    /// `actual`: the pages the driver says the balloon holds.
    actual: u32,
    on_change: Option<Box<dyn Fn(u32) + Send>>,
    mem: Option<GuestMemory>,
    interrupt: Option<Arc<dyn VirtioInterrupt>>,
    queues: Vec<Queue>,
    pending_queues: Option<Vec<virtio_queue::QueueState>>,
    /// The head of the statistics buffer the device holds.
    stats_head: Option<u16>,
    stats: BalloonStats,
    /// Bytes handed back to the host since the device was made.
    released: u64,
}

impl Balloon {
    /// A balloon asking for `target_pages` pages from the start.
    pub fn new(id: impl Into<String>, target_pages: u32) -> Self {
        Self {
            id: id.into(),
            queue_sizes: [QUEUE_SIZE; 4],
            features: F_STATS_VQ | F_REPORTING | F_RING_EVENT_IDX,
            acked_features: 0,
            num_pages: target_pages,
            actual: 0,
            on_change: None,
            mem: None,
            interrupt: None,
            queues: Vec::new(),
            pending_queues: None,
            stats_head: None,
            stats: Vec::new(),
            released: 0,
        }
    }

    /// Ask the balloon to hold `pages` pages of [`BALLOON_PAGE`] bytes. A
    /// driver that is running learns of it through a configuration
    /// interrupt.
    pub fn set_target_pages(&mut self, pages: u32) {
        if self.num_pages == pages {
            return;
        }
        self.num_pages = pages;
        if let Some(interrupt) = &self.interrupt {
            interrupt.notify_config();
        }
    }

    /// Notify the host when the number of pages held changes.
    pub fn on_actual_change(&mut self, notify: impl Fn(u32) + Send + 'static) {
        self.on_change = Some(Box::new(notify));
    }

    fn set_actual(&mut self, pages: u32) {
        if self.actual != pages {
            self.actual = pages;
            if let Some(notify) = &self.on_change {
                notify(pages);
            }
        }
    }

    /// The pages the host asks for.
    pub fn target_pages(&self) -> u32 {
        self.num_pages
    }

    /// The pages the driver says the balloon holds.
    pub fn actual_pages(&self) -> u32 {
        self.actual
    }

    /// The statistics the driver last gave.
    pub fn stats(&self) -> &[(u16, u64)] {
        &self.stats
    }

    /// Bytes of guest RAM handed back to the host, by inflates and by
    /// reports together.
    pub fn released_bytes(&self) -> u64 {
        self.released
    }

    /// Hand the held statistics buffer back, so the driver fills it again.
    /// `false`: the device holds none.
    pub fn request_stats(&mut self) -> bool {
        let Some(index) = self.index_of(Role::Stats) else {
            return false;
        };
        let Some(head) = self.stats_head.take() else {
            return false;
        };
        let (Some(mem), Some(interrupt)) = (self.mem.clone(), self.interrupt.clone()) else {
            self.stats_head = Some(head);
            return false;
        };
        let Some(queue) = self.queues.get_mut(index) else {
            return false;
        };
        if queue.add_used(&mem, head, 0).is_err() {
            return false;
        }
        if super::used_needs_interrupt(queue, &mem) {
            interrupt.notify_queue(index as u16);
        }
        true
    }

    /// The queue roles in index order, for the features the driver took.
    fn roles(&self) -> Vec<Role> {
        let mut roles = vec![Role::Inflate, Role::Deflate];
        if self.acked_features & F_STATS_VQ != 0 {
            roles.push(Role::Stats);
        }
        if self.acked_features & F_REPORTING != 0 {
            roles.push(Role::Reporting);
        }
        roles
    }

    fn index_of(&self, role: Role) -> Option<usize> {
        self.roles().iter().position(|&r| r == role)
    }

    fn process_queue(&mut self, index: usize) {
        let Some(role) = self.roles().get(index).copied() else {
            return;
        };
        let (Some(mem), Some(interrupt)) = (self.mem.clone(), self.interrupt.clone()) else {
            return;
        };
        if !self.queues.get(index).is_some_and(|q| q.ready()) {
            return;
        }
        let mut used_any = false;
        loop {
            if !super::avail_idx_in_range(&self.queues[index], &mem) {
                break;
            }
            while let Some(chain) = self.queues[index].pop_descriptor_chain(&mem) {
                let head = chain.head_index();
                let buffers: Vec<(u64, u64, bool)> = chain
                    .map(|d| (d.addr().0, u64::from(d.len()), d.is_write_only()))
                    .collect();
                match role {
                    Role::Inflate => self.inflate(&mem, &buffers),
                    Role::Deflate => {}
                    Role::Reporting => {
                        for &(addr, len, _) in &buffers {
                            self.released += release(&mem, addr, len);
                        }
                    }
                    Role::Stats => {
                        self.read_stats(&mem, &buffers);
                        // A driver queues one buffer at a time; one that
                        // queues another gets the older one back.
                        if let Some(old) = self.stats_head.replace(head)
                            && self.queues[index].add_used(&mem, old, 0).is_ok()
                        {
                            used_any = true;
                        }
                        continue;
                    }
                }
                if self.queues[index].add_used(&mem, head, 0).is_err() {
                    break;
                }
                used_any = true;
            }
            match self.queues[index].enable_notification(&mem) {
                Ok(true) => continue,
                _ => break,
            }
        }
        if used_any && super::used_needs_interrupt(&mut self.queues[index], &mem) {
            interrupt.notify_queue(index as u16);
        }
    }

    /// Release the pages whose frame numbers the readable buffers hold,
    /// one call per run of consecutive frames.
    fn inflate(&mut self, mem: &GuestMemory, buffers: &[(u64, u64, bool)]) {
        let mut pfns = Vec::new();
        let mut budget = MAX_CHAIN_BYTES;
        for &(addr, len, write_only) in buffers {
            if write_only {
                continue;
            }
            let len = len.min(budget);
            budget -= len;
            let mut bytes = vec![0u8; (len - len % 4) as usize];
            if mem.read_slice(&mut bytes, GuestAddress(addr)).is_err() {
                continue;
            }
            pfns.extend(
                bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|b| u32::from_le_bytes(*b)),
            );
        }
        for (start, pages) in page_runs(&pfns) {
            self.released += release(mem, start * BALLOON_PAGE, pages * BALLOON_PAGE);
        }
    }

    fn read_stats(&mut self, mem: &GuestMemory, buffers: &[(u64, u64, bool)]) {
        let mut bytes = Vec::new();
        for &(addr, len, write_only) in buffers {
            if write_only {
                continue;
            }
            let room = (MAX_CHAIN_BYTES as usize).saturating_sub(bytes.len());
            let len = (len as usize).min(room);
            let mut part = vec![0u8; len];
            if mem.read_slice(&mut part, GuestAddress(addr)).is_ok() {
                bytes.extend_from_slice(&part);
            }
        }
        self.stats = bytes
            .as_chunks::<STAT_BYTES>()
            .0
            .iter()
            .map(|s| {
                (
                    u16::from_le_bytes([s[0], s[1]]),
                    u64::from_le_bytes(s[2..10].try_into().unwrap()),
                )
            })
            .collect();
    }
}

/// Sorted runs of consecutive page frames, as (first frame, frame count).
/// A frame given twice counts once.
pub fn page_runs(pfns: &[u32]) -> Vec<(u64, u64)> {
    let mut sorted: Vec<u64> = pfns.iter().map(|&p| u64::from(p)).collect();
    sorted.sort_unstable();
    sorted.dedup();
    let mut runs: Vec<(u64, u64)> = Vec::new();
    for pfn in sorted {
        match runs.last_mut() {
            Some((start, count)) if *start + *count == pfn => *count += 1,
            _ => runs.push((pfn, 1)),
        }
    }
    runs
}

/// Hand the host back the guest RAM in `len` bytes at `gpa`, with one call
/// per region it touches: `MADV_DONTNEED` on an anonymous region,
/// `fallocate(PUNCH_HOLE)` on a memfd region. Afterwards the guest reads
/// zeros there. The parts outside RAM, not whole pages, or in a region
/// whose writes are discarded are left alone. Gives the bytes released.
pub fn release(mem: &GuestMemory, gpa: u64, len: u64) -> u64 {
    let page = BALLOON_PAGE;
    if len == 0 || !gpa.is_multiple_of(page) || !len.is_multiple_of(page) {
        return 0;
    }
    let Some(end) = gpa.checked_add(len) else {
        return 0;
    };
    let mut released = 0;
    for region in mem.iter() {
        let start = region.start_addr().0;
        let stop = start + region.len();
        let (from, to) = (gpa.max(start), end.min(stop));
        if from >= to || region.get_mmap().bitmap().discards() {
            continue;
        }
        let (offset, count) = (from - start, to - from);
        let done = match region.file_offset() {
            Some(file) => {
                let Some(at) = file.start().checked_add(offset) else {
                    continue;
                };
                // SAFETY: a plain syscall on a descriptor the region owns.
                // The hole lies inside the part of the file the region maps.
                unsafe {
                    libc::fallocate(
                        file.file().as_raw_fd(),
                        libc::FALLOC_FL_PUNCH_HOLE | libc::FALLOC_FL_KEEP_SIZE,
                        at as libc::off_t,
                        count as libc::off_t,
                    )
                }
            }
            // SAFETY: whole pages inside the region's own private
            // anonymous mapping. The mapping stays; the next access maps a
            // zero page, whichever thread makes it.
            None => unsafe {
                libc::madvise(
                    region.as_ptr().add(offset as usize).cast(),
                    count as usize,
                    libc::MADV_DONTNEED,
                )
            },
        };
        if done != 0 {
            log::debug!(
                "balloon: releasing guest RAM {from:#x}+{count:#x}: {}",
                std::io::Error::last_os_error()
            );
            continue;
        }
        // The pages changed under any write watch, as a write would.
        region
            .get_mmap()
            .bitmap()
            .mark_dirty(offset as usize, count as usize);
        released += count;
    }
    released
}

impl VirtioDevice for Balloon {
    fn device_type(&self) -> u32 {
        VIRTIO_ID_BALLOON
    }

    fn queue_max_sizes(&self) -> &[u16] {
        &self.queue_sizes
    }

    fn features(&self) -> u64 {
        self.features
    }

    fn ack_features(&mut self, features: u64) {
        self.acked_features = features & self.features;
    }

    fn config_len(&self) -> u64 {
        CONFIG_LEN as u64
    }

    fn read_config(&self, offset: u64, data: &mut [u8]) {
        let mut config = [0u8; CONFIG_LEN];
        config[0..4].copy_from_slice(&self.num_pages.to_le_bytes());
        config[4..8].copy_from_slice(&self.actual.to_le_bytes());
        data.fill(0);
        let Ok(start) = usize::try_from(offset) else {
            return;
        };
        if start >= CONFIG_LEN {
            return;
        }
        let n = data.len().min(CONFIG_LEN - start);
        data[..n].copy_from_slice(&config[start..start + n]);
    }

    fn write_config(&mut self, offset: u64, data: &[u8]) {
        // Only `actual` is the driver's to write.
        let mut actual = self.actual.to_le_bytes();
        for (i, &byte) in data.iter().enumerate() {
            let Some(at) = offset.checked_add(i as u64) else {
                return;
            };
            if (4..8).contains(&at) {
                actual[(at - 4) as usize] = byte;
            }
        }
        self.set_actual(u32::from_le_bytes(actual));
    }

    fn activate(
        &mut self,
        mem: GuestMemory,
        interrupt: Arc<dyn VirtioInterrupt>,
        mut queues: Vec<Queue>,
    ) -> Result<(), DeviceError> {
        if let Some(states) = self.pending_queues.take() {
            for (queue, state) in queues.iter_mut().zip(states) {
                if let Ok(q) = Queue::try_from(state) {
                    *queue = q;
                }
            }
        }
        self.mem = Some(mem);
        self.interrupt = Some(interrupt);
        self.queues = queues;
        Ok(())
    }

    fn queue_notify(&mut self, index: u16) {
        self.process_queue(index as usize);
    }

    fn reset(&mut self) {
        self.acked_features = 0;
        self.set_actual(0);
        self.mem = None;
        self.interrupt = None;
        self.queues.clear();
        self.pending_queues = None;
        self.stats_head = None;
    }
}

/// Snapshot layout: magic, version, acked features, `num_pages`, `actual`,
/// the held statistics head (a flag and the index), the statistics, then
/// one state per queue. The transport restores the driver's queue
/// configuration; the device restores its ring positions.
impl Snapshot for Balloon {
    fn state_id(&self) -> String {
        self.id.clone()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        let mut out = Vec::new();
        out.extend_from_slice(&SNAPSHOT_MAGIC.to_le_bytes());
        out.push(SNAPSHOT_VERSION);
        out.extend_from_slice(&self.acked_features.to_le_bytes());
        out.extend_from_slice(&self.num_pages.to_le_bytes());
        out.extend_from_slice(&self.actual.to_le_bytes());
        out.push(self.stats_head.is_some() as u8);
        out.extend_from_slice(&self.stats_head.unwrap_or(0).to_le_bytes());
        out.extend_from_slice(&(self.stats.len() as u16).to_le_bytes());
        for &(tag, value) in &self.stats {
            out.extend_from_slice(&tag.to_le_bytes());
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.extend_from_slice(&(self.queues.len() as u16).to_le_bytes());
        for q in &self.queues {
            let s = q.state();
            out.extend_from_slice(&s.max_size.to_le_bytes());
            out.extend_from_slice(&s.next_avail.to_le_bytes());
            out.extend_from_slice(&s.next_used.to_le_bytes());
            out.push(s.event_idx_enabled as u8);
            out.extend_from_slice(&s.size.to_le_bytes());
            out.push(s.ready as u8);
            out.extend_from_slice(&s.desc_table.to_le_bytes());
            out.extend_from_slice(&s.avail_ring.to_le_bytes());
            out.extend_from_slice(&s.used_ring.to_le_bytes());
        }
        Ok(out)
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        let bad = || DeviceError::State(format!("{}: bad balloon state", self.id));
        let mut cur = 0usize;
        let mut take = |len: usize| -> Result<&[u8], DeviceError> {
            let end = cur.checked_add(len).ok_or_else(bad)?;
            let slice = state.get(cur..end).ok_or_else(bad)?;
            cur = end;
            Ok(slice)
        };
        let u16of = |s: &[u8]| u16::from_le_bytes(s.try_into().unwrap());
        let u32of = |s: &[u8]| u32::from_le_bytes(s.try_into().unwrap());
        let u64of = |s: &[u8]| u64::from_le_bytes(s.try_into().unwrap());
        if u32of(take(4)?) != SNAPSHOT_MAGIC {
            return Err(bad());
        }
        let version = take(1)?[0];
        if version != SNAPSHOT_VERSION {
            return Err(DeviceError::State(format!(
                "{}: balloon state version {version} is not {SNAPSHOT_VERSION}",
                self.id
            )));
        }
        let acked = u64of(take(8)?);
        let num_pages = u32of(take(4)?);
        let actual = u32of(take(4)?);
        let held = take(1)?[0] != 0;
        let head = u16of(take(2)?);
        let count = u16of(take(2)?) as usize;
        let mut stats = Vec::with_capacity(count);
        for _ in 0..count {
            let s = take(STAT_BYTES)?;
            stats.push((u16of(&s[0..2]), u64of(&s[2..10])));
        }
        let queues = u16of(take(2)?) as usize;
        let mut states = Vec::with_capacity(queues);
        for _ in 0..queues {
            let b = take(QUEUE_STATE_BYTES)?;
            states.push(virtio_queue::QueueState {
                max_size: u16of(&b[0..2]),
                next_avail: u16of(&b[2..4]),
                next_used: u16of(&b[4..6]),
                event_idx_enabled: b[6] != 0,
                size: u16of(&b[7..9]),
                ready: b[9] != 0,
                desc_table: u64of(&b[10..18]),
                avail_ring: u64of(&b[18..26]),
                used_ring: u64of(&b[26..34]),
            });
        }
        if cur != state.len() || queues > self.queue_sizes.len() {
            return Err(bad());
        }
        self.acked_features = acked & self.features;
        self.num_pages = num_pages;
        self.stats_head = held.then_some(head);
        self.stats = stats;
        if self.mem.is_some() {
            for (q, s) in self.queues.iter_mut().zip(states) {
                *q = Queue::try_from(s).map_err(|_| bad())?;
            }
        } else {
            self.pending_queues = Some(states);
        }
        self.set_actual(actual);
        Ok(())
    }
}

#[cfg(test)]
#[path = "balloon_tests.rs"]
mod tests;
