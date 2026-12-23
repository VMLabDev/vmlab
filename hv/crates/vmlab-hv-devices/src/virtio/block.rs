//! virtio-blk over the disk-format seam (VIRTIO 1.2 §5.2).
//!
//! [`Block`] runs any `Box<dyn vmlab_disk::DiskImage>` behind the virtio-pci
//! transport. Its queue handler uses the blocking disk seam. The binary wraps
//! it in [`super::worker::QueueWorker`] so disk I/O does not block a vCPU.
//! Read-only images advertise `VIRTIO_BLK_F_RO` and fail
//! writes, discards included, as the spec requires.
//!
//! A flush is the one request whose host work can take seconds: the syncs
//! of the image file wait for the host's storage, behind whatever else it
//! writes. Under the worker the syncs run on a thread of their own
//! (card #1625): reads go on meanwhile, and every other request waits in
//! ring order until the flush ends, so the image sees nothing but reads
//! between the steps of its flush ([`vmlab_disk::DiskImage::flush_start`]).
//! A guest whose processes all wait for a read behind a flush otherwise
//! sleeps with every vCPU idle until the host's sync returns.

use std::cell::Cell;
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::sync::Arc;

use virtio_queue::desc::split::Descriptor;
use virtio_queue::{DescriptorChain, Queue, QueueT};
use vm_memory::bitmap::Bitmap;
use vm_memory::{
    Address, ByteValued, Bytes, GuestAddress, GuestMemoryBackend, GuestMemoryRegion, Le32, Le64,
    VolatileSlice,
};

use crate::sync_errors::SyncErrors;
use crate::{
    DeviceError, GuestMemory, GuestRegion, GuestSlice, QueueWake, Snapshot, VirtioDevice,
    VirtioInterrupt,
};

/// A request as popped from a queue: it owns its handle on guest memory, so
/// that it can wait for a flush outside the call that popped it.
type Chain = DescriptorChain<Arc<GuestMemory>>;

/// A guest flush whose syncs run off the queue thread (card #1625).
struct Flushing {
    /// The flush requests it completes, each with its queue. Without any a
    /// reset gave the flush up. Its result still counts: the host reports an
    /// error of its storage once.
    chains: Vec<(usize, Chain)>,
    /// The result of the sync that runs, put there before its thread kicks
    /// the queue.
    result: Arc<parking_lot::Mutex<Option<std::io::Result<()>>>>,
    /// The thread of that sync.
    thread: Option<std::thread::JoinHandle<()>>,
}

/// The bitmap slice of a [`GuestSlice`].
type Hook<'a> = vm_memory::bitmap::RefSlice<'a, crate::WriteDiscard>;

/// Virtio device id for a block device.
pub const VIRTIO_ID_BLOCK: u32 = 2;

/// Logical sector size; virtio-blk capacity is in these units.
const SECTOR_SIZE: u64 = 512;
/// Maximum virtqueue size offered to the driver.
const QUEUE_MAX_SIZE: u16 = 256;

// Device feature bits (VIRTIO 1.2 §5.2.3). These are low-word device
// features — bits 5, 9 and 13 — NOT transport features: shifting them into
// the high word makes F_FLUSH land on bit 41, which is VIRTIO_F_ADMIN_VQ,
// and the Linux driver then demands the 1.2-sized common config (the real
// guest rejects the device with -EINVAL exactly there).
const F_RO: u64 = 1 << 5;
const F_SEG_MAX: u64 = 1 << 2;
const F_FLUSH: u64 = 1 << 9;
const F_DISCARD: u64 = 1 << 13;
// Transport features the device opts into (VIRTIO 1.2 §6).
const F_RING_EVENT_IDX: u64 = 1 << 29;
const F_RING_INDIRECT_DESC: u64 = 1 << 28;
/// Legacy split-ring flag suppressing completion interrupts.
const AVAIL_F_NO_INTERRUPT: u16 = 1;

// Request types (VIRTIO 1.2 §5.2.5).
const T_IN: u32 = 0;
const T_OUT: u32 = 1;
const T_FLUSH: u32 = 4;
const T_GET_ID: u32 = 8;
const T_DISCARD: u32 = 11;
/// Legacy barrier flag some older drivers set on IN/OUT; ignored.
const T_BARRIER: u32 = 0x8000_0000;

/// `max_discard_seg`: the ranges one `T_DISCARD` request may hold.
const MAX_DISCARD_SEG: u32 = 1;

/// The most one request stages in host memory at a time on the
/// scatter-gather path. The guest picks the length of a descriptor chain,
/// and descriptors may alias one region, so that length is no bound.
const IO_CHUNK: usize = 1 << 20;

// Request completion statuses (VIRTIO 1.2 §5.2.5).
const S_OK: u8 = 0;
const S_IOERR: u8 = 1;
const S_UNSUPP: u8 = 2;

/// Bytes of device-specific configuration exposed at offset 0 (the
/// `virtio_blk_config` layout of VIRTIO 1.2 §5.2.4 through the discard
/// fields).
const CONFIG_LEN: usize = 68;
/// Offset of `capacity` within the configuration.
const OFF_CAPACITY: usize = 0;
/// Offset of `writeback` (the `wce` field) within the configuration.
const OFF_WRITEBACK: usize = 32;
/// Offset of `max_discard_sectors` within the configuration, followed by
/// `max_discard_seg`.
const OFF_DISCARD: usize = 36;
/// Length of the device serial returned by `VIRTIO_BLK_T_GET_ID`.
const SERIAL_LEN: usize = 20;

/// Request header the driver places at the head of each descriptor chain.
#[repr(C)]
#[derive(Clone, Copy)]
struct ReqHeader {
    kind: Le32,
    reserved: Le32,
    sector: Le64,
}

/// SAFETY: `ReqHeader` contains only `Le32`/`Le64` plain-old-data fields and
/// no padding, so any byte pattern is a valid value.
unsafe impl ByteValued for ReqHeader {}

/// One `virtio_blk_discard_write_zeroes` range.
#[repr(C)]
#[derive(Clone, Copy)]
struct DiscardRange {
    sector: Le64,
    num_sectors: Le32,
    flags: Le32,
}

/// SAFETY: `DiscardRange` contains only `Le32`/`Le64` plain-old-data fields
/// and no padding, so any byte pattern is a valid value.
unsafe impl ByteValued for DiscardRange {}

/// Bounded split-ring walk (VIRTIO 1.2 sections 2.7.5 and 2.7.5.3).
/// Metadata usually fits in one region. Resolve it directly rather than
/// constructing a guest-memory slice iterator for each 16-byte descriptor.
struct ReadDescriptors<'a> {
    access: GuestAccess<'a>,
    table: GuestAddress,
    table_slice: Option<GuestSlice<'a>>,
    entries: u16,
    index: u16,
    remaining: u16,
    bytes: u32,
    indirect_allowed: bool,
    indirect: bool,
    finished: bool,
}

/// The type of the request of `chain`, from a header that its first
/// descriptor holds whole: `None` for any other layout, which a flush in
/// flight holds back as it does a write.
fn request_kind(mem: &GuestMemory, chain: &Chain) -> Option<u32> {
    let first = chain.clone().next()?;
    if first.is_write_only() || (first.len() as usize) < size_of::<ReqHeader>() {
        return None;
    }
    let kind: u32 = mem.read_obj(first.addr()).ok()?;
    Some(u32::from_le(kind) & !T_BARRIER)
}

/// Write the status of a request that moved no data, a flush: the bytes
/// written.
fn finish_request(mem: &GuestMemory, chain: Chain, status: u8) -> usize {
    match chain.writer(mem) {
        Ok(mut writer) => write_status(&mut writer, status),
        Err(_) => 0,
    }
}

/// Write `status` at the end of the writable part of a request: the bytes
/// written in all.
fn write_status(writer: &mut virtio_queue::Writer<'_, Hook<'_>>, status: u8) -> usize {
    // The status byte terminates the chain: it belongs at the very end
    // of the writable descriptors. When the request produced no data
    // (a failure, or a command with no payload) the writer has not
    // consumed the data descriptors, so split the tail off and write
    // there instead of at the front.
    let remaining = writer.available_bytes();
    if remaining > 1 {
        if let Ok(mut tail) = writer.split_at(remaining - 1) {
            let _ = tail.write_all(&[status]);
            return writer.bytes_written() + tail.bytes_written();
        }
        return writer.bytes_written();
    }
    let _ = writer.write_all(&[status]);
    writer.bytes_written()
}

/// Cache a region only for this request. The borrowed memory map cannot
/// change, and every access still checks its address and length.
struct GuestAccess<'a> {
    mem: &'a GuestMemory,
    region: Cell<Option<&'a GuestRegion>>,
}

impl<'a> GuestAccess<'a> {
    fn region(
        &self,
        address: GuestAddress,
    ) -> Option<(&'a GuestRegion, vm_memory::MemoryRegionAddress)> {
        let (region, offset) = self
            .region
            .get()
            .and_then(|region| {
                region
                    .to_region_addr(address)
                    .map(|offset| (region, offset))
            })
            .or_else(|| {
                let region = self.mem.find_region(address)?;
                Some((region, region.to_region_addr(address)?))
            })?;
        self.region.set(Some(region));
        Some((region, offset))
    }

    fn slice(&self, address: GuestAddress, len: usize) -> Option<GuestSlice<'a>> {
        let (region, offset) = self.region(address)?;
        region.get_slice(offset, len).ok()
    }

    fn span(&self, address: GuestAddress, max_len: usize) -> Option<GuestSlice<'a>> {
        let (region, offset) = self.region(address)?;
        let len = max_len.min((region.len() - offset.raw_value()) as usize);
        region.get_slice(offset, len).ok()
    }

    fn object<T: ByteValued>(&self, address: GuestAddress) -> Option<T> {
        match self.slice(address, size_of::<T>()) {
            Some(slice) => slice.read_obj(0).ok(),
            None => self.mem.read_obj(address).ok(),
        }
    }
}

/// Marks the spans as written when the kernel has filled them.
struct Written<'s, 'a>(&'s [Option<GuestSlice<'a>>]);

impl Drop for Written<'_, '_> {
    fn drop(&mut self) {
        for slice in self.0.iter().flatten() {
            slice.bitmap().mark_dirty(0, slice.len());
        }
    }
}

struct GuestReadTarget<'a, 'b> {
    access: GuestAccess<'a>,
    ranges: &'b [(GuestAddress, usize)],
    index: usize,
    offset: usize,
    remaining: usize,
}

impl<'a> GuestReadTarget<'a, '_> {
    fn next_span(&mut self, len: usize) -> vmlab_disk::Result<GuestSlice<'a>> {
        let invalid = || vmlab_disk::Error::Unsupported("block read target is out of range".into());
        if len == 0 || self.remaining == 0 {
            return Err(invalid());
        }
        let &(base, count) = self.ranges.get(self.index).ok_or_else(invalid)?;
        let address = base.checked_add(self.offset as u64).ok_or_else(invalid)?;
        let slice = self
            .access
            .span(address, len.min(self.remaining).min(count - self.offset))
            .ok_or_else(invalid)?;
        self.offset += slice.len();
        self.remaining -= slice.len();
        if self.offset == count {
            self.index += 1;
            self.offset = 0;
        }
        Ok(slice)
    }
}

impl vmlab_disk::ReadTarget for GuestReadTarget<'_, '_> {
    fn zero(&mut self, mut len: usize) -> vmlab_disk::Result<()> {
        while len != 0 {
            let slice = self.next_span(len)?;
            let guard = slice.ptr_guard_mut();
            // SAFETY: the guard retains a validated writable guest mapping
            // for slice.len() bytes. No Rust reference aliases those bytes.
            unsafe { std::ptr::write_bytes(guard.as_ptr(), 0, slice.len()) };
            slice.bitmap().mark_dirty(0, slice.len());
            len -= slice.len();
        }
        Ok(())
    }

    fn write_all(&mut self, mut bytes: &[u8]) -> vmlab_disk::Result<()> {
        while !bytes.is_empty() {
            let slice = self.next_span(bytes.len())?;
            slice.copy_from(&bytes[..slice.len()]);
            bytes = &bytes[slice.len()..];
        }
        Ok(())
    }

    fn read_file(
        &mut self,
        file: &std::fs::File,
        mut offset: u64,
        mut len: usize,
    ) -> vmlab_disk::Result<()> {
        // A fixed batch stays below Linux's IOV_MAX without a per-request
        // allocation. Guards retain every mapping throughout all short reads.
        const BATCH: usize = 256;
        while len != 0 {
            let mut slices: [Option<GuestSlice<'_>>; BATCH] = std::array::from_fn(|_| None);
            let mut count = 0;
            let mut bytes = 0;
            while count < BATCH && bytes < len {
                let slice = self.next_span(len - bytes)?;
                bytes += slice.len();
                slices[count] = Some(slice);
                count += 1;
            }
            // Told of the write after it, also when the read fails part way:
            // a region that discards writes must see every one of them.
            let _written = Written(&slices[..count]);
            let guards: [_; BATCH] =
                std::array::from_fn(|i| slices[i].as_ref().map(|slice| slice.ptr_guard_mut()));
            let mut vectors: [_; BATCH] = std::array::from_fn(|i| libc::iovec {
                iov_base: guards[i]
                    .as_ref()
                    .map_or(std::ptr::null_mut(), |guard| guard.as_ptr().cast()),
                iov_len: slices[i].as_ref().map_or(0, VolatileSlice::len),
            });
            let mut first = 0;
            while first < count {
                let position: libc::off_t = offset.try_into().map_err(|_| {
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "disk offset exceeds off_t",
                    )
                })?;
                // SAFETY: each vector names a validated writable volatile
                // slice retained by slices and guards until the read finishes.
                // No Rust reference to guest bytes is created.
                let read = unsafe {
                    libc::preadv(
                        file.as_raw_fd(),
                        vectors[first..count].as_ptr(),
                        (count - first) as i32,
                        position,
                    )
                };
                if read < 0 {
                    let error = std::io::Error::last_os_error();
                    if error.kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    return Err(error.into());
                }
                if read == 0 {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::UnexpectedEof,
                        "short block file read",
                    )
                    .into());
                }
                offset += read as u64;
                let mut consumed = read as usize;
                while consumed != 0 {
                    let vector = &mut vectors[first];
                    let used = consumed.min(vector.iov_len);
                    vector.iov_base = vector.iov_base.cast::<u8>().wrapping_add(used).cast();
                    vector.iov_len -= used;
                    consumed -= used;
                    if vector.iov_len == 0 {
                        first += 1;
                    }
                }
            }
            len -= bytes;
        }
        Ok(())
    }
}

impl ReadDescriptors<'_> {
    fn next(&mut self) -> Result<Option<Descriptor>, ()> {
        loop {
            if self.finished {
                return Ok(None);
            }
            if self.remaining == 0 || self.index >= self.entries {
                return Err(());
            }
            let address = self
                .table
                .checked_add(u64::from(self.index) * size_of::<Descriptor>() as u64)
                .ok_or(())?;
            let desc: Descriptor = match &self.table_slice {
                Some(slice) => slice
                    .read_obj(usize::from(self.index) * size_of::<Descriptor>())
                    .map_err(|_| ())?,
                None => self.access.object(address).ok_or(())?,
            };
            if desc.refers_to_indirect_table() {
                let len = desc.len() as usize;
                if !self.indirect_allowed
                    || self.indirect
                    || desc.has_next()
                    || len == 0
                    || !len.is_multiple_of(size_of::<Descriptor>())
                {
                    return Err(());
                }
                self.entries = (len / size_of::<Descriptor>()).try_into().map_err(|_| ())?;
                self.table = desc.addr();
                self.table_slice = self.access.slice(self.table, len);
                self.index = 0;
                self.indirect = true;
                continue;
            }
            self.bytes = self.bytes.checked_add(desc.len()).ok_or(())?;
            self.remaining -= 1;
            self.finished = !desc.has_next();
            self.index = desc.next();
            return Ok(Some(desc));
        }
    }
}

/// Snapshot format magic: "VBLK".
const SNAPSHOT_MAGIC: u32 = 0x4B4C_4256;
/// Serialized bytes per queue state (see [`virtio_queue::QueueState`]).
const QUEUE_STATE_BYTES: usize = 2 + 2 + 2 + 1 + 2 + 1 + 8 + 8 + 8;

/// A virtio-blk device over one disk image.
pub struct Block {
    id: String,
    disk: Box<dyn vmlab_disk::DiskImage>,
    /// Guest-visible device-specific configuration (capacity, discard limits).
    config: [u8; CONFIG_LEN],
    features: u64,
    acked_features: u64,
    /// Present once `activate` ran; cleared by `reset`.
    mem: Option<Arc<GuestMemory>>,
    interrupt: Option<Arc<dyn VirtioInterrupt>>,
    queues: Vec<Queue>,
    queue_sizes: Vec<u16>,
    /// Queue states restored before activation, applied by `activate`.
    pending_queues: Option<Vec<Queue>>,
    /// What `VIRTIO_BLK_T_GET_ID` answers, NUL-padded to the 20 bytes the
    /// request carries. Set by the machine at build time and never
    /// snapshotted: it is a property of where the disk sits, not of its
    /// state.
    serial: [u8; SERIAL_LEN],
    /// Reused scratch for buffered requests; never snapshotted.
    io_buffer: Vec<u8>,
    /// Coalesced guest ranges for reads, rebuilt without retaining guest pointers.
    read_ranges: Vec<(GuestAddress, usize)>,
    /// The kick of a queue from the thread of a flush's sync. Without it a
    /// flush runs in `queue_notify`.
    wake: Option<QueueWake>,
    /// The flush in flight.
    flushing: Option<Flushing>,
    /// Which flush reports a sync that failed. A snapshot does not hold it:
    /// only a raw image works on after a failed sync, and it takes no
    /// snapshot.
    sync_errors: SyncErrors,
    /// What the queues gave while a flush was in flight, other than reads:
    /// it waits for the flush's end, in ring order.
    held: VecDeque<(usize, Chain)>,
}

impl Block {
    /// New block device over `disk`. A read-only image yields a read-only
    /// device; a writable image also advertises DISCARD, which the image
    /// implementation is free to treat as a hint.
    pub fn new(id: impl Into<String>, disk: Box<dyn vmlab_disk::DiskImage>) -> Self {
        let read_only = disk.read_only();
        let capacity = disk.size() / SECTOR_SIZE;
        let mut features = F_RING_EVENT_IDX | F_RING_INDIRECT_DESC | F_SEG_MAX | F_FLUSH;
        if read_only {
            features |= F_RO;
        } else {
            features |= F_DISCARD;
        }

        let mut config = [0u8; CONFIG_LEN];
        config[OFF_CAPACITY..OFF_CAPACITY + 8].copy_from_slice(&capacity.to_le_bytes());
        // Reserve a descriptor for the header and one for the status.
        config[12..16].copy_from_slice(&u32::from(QUEUE_MAX_SIZE - 2).to_le_bytes());
        config[20..24].copy_from_slice(&(SECTOR_SIZE as u32).to_le_bytes());
        config[OFF_WRITEBACK] = 1; // writes are flushed through the seam
        if !read_only {
            config[OFF_DISCARD..OFF_DISCARD + 4].copy_from_slice(&u32::MAX.to_le_bytes());
            config[OFF_DISCARD + 4..OFF_DISCARD + 8]
                .copy_from_slice(&MAX_DISCARD_SEG.to_le_bytes());
            // discard_sector_alignment 0; write-zeroes fields stay zero (the
            // feature is not advertised).
        }

        Self {
            id: id.into(),
            disk,
            config,
            features,
            acked_features: 0,
            mem: None,
            interrupt: None,
            queues: Vec::new(),
            queue_sizes: vec![QUEUE_MAX_SIZE],
            pending_queues: None,
            // No serial, as QEMU's virtio-blk without `serial=`.
            serial: [0; SERIAL_LEN],
            io_buffer: Vec::new(),
            read_ranges: Vec::new(),
            wake: None,
            flushing: None,
            sync_errors: SyncErrors::default(),
            held: VecDeque::new(),
        }
    }

    /// The serial `VIRTIO_BLK_T_GET_ID` reports. VIRTIO 1.2 §5.2.6 gives it
    /// 20 bytes, NUL-terminated only when shorter, so a longer one is cut.
    pub fn with_serial(mut self, serial: &str) -> Self {
        let bytes = serial.as_bytes();
        let len = bytes.len().min(SERIAL_LEN);
        self.serial = [0; SERIAL_LEN];
        self.serial[..len].copy_from_slice(&bytes[..len]);
        self
    }

    /// Configure the request queues before transport construction.
    pub fn with_num_queues(mut self, count: u16) -> Result<Self, DeviceError> {
        if count == 0 || count > 256 || self.mem.is_some() {
            return Err(DeviceError::State(
                "invalid block queue count or active device".into(),
            ));
        }
        self.queue_sizes = vec![QUEUE_MAX_SIZE; count as usize];
        self.config[34..36].copy_from_slice(&count.to_le_bytes());
        if count > 1 {
            self.features |= 1 << 12;
        } else {
            self.features &= !(1 << 12);
        }
        Ok(self)
    }

    /// Process every available request on queue `index`, publish them on the
    /// used ring and raise the queue interrupt once. A flush in flight that
    /// ended goes on first, on whichever queue the kick came.
    fn process_queue(&mut self, index: usize) {
        let Some(mem) = self.mem.clone() else { return };
        let Some(interrupt) = self.interrupt.clone() else {
            return;
        };
        self.advance_flush(&mem, interrupt.as_ref(), false);
        if !self.queues.get(index).is_some_and(|q| q.ready()) {
            return;
        }

        // With VIRTIO_F_EVENT_IDX negotiated, driver kicks are suppressed
        // once the device has consumed buffers, until the device publishes
        // the new avail_event (`enable_notification`). Drain, re-enable,
        // and drain again if buffers arrived while the event was being
        // published — the loop the spec's suppression mechanism expects.
        let mut used_any = false;
        loop {
            // An avail index beyond the queue size yields no chain and still
            // reads as "buffers waiting": stop, or this loop never ends.
            if !super::avail_idx_in_range(&self.queues[index], &*mem) {
                break;
            }
            // A ring that shows buffers and yields no chain is broken (the
            // queue library takes none from an available ring at address 0,
            // where an unaligned address the driver writes leaves it): stop,
            // as for an index out of range, or this loop never ends.
            let mut popped = false;
            while let Some(chain) = self
                .queues
                .get_mut(index)
                .and_then(|q| q.pop_descriptor_chain(mem.clone()))
            {
                popped = true;
                let (head, written) = if self.wake.is_some() {
                    match self.take_request(&mem, index, chain) {
                        Some(done) => done,
                        None => continue,
                    }
                } else {
                    let head = chain.head_index();
                    let table = self.queues[index].desc_table();
                    let size = self.queues[index].size();
                    (head, self.handle_chain(&mem, chain, table, size))
                };
                // The used ring lives in guest memory validated at
                // activation; failing here means the guest corrupted it,
                // and the only recourse is to drop the request.
                match self
                    .queues
                    .get_mut(index)
                    .and_then(|q| q.add_used(&*mem, head, written as u32).ok())
                {
                    Some(()) => used_any = true,
                    None => break,
                }
            }
            match self
                .queues
                .get_mut(index)
                .and_then(|q| q.enable_notification(&*mem).ok())
            {
                // Buffers arrived while publishing the event: drain them.
                Some(true) if popped => continue,
                _ => break,
            }
        }
        if used_any {
            self.notify_used(&mem, interrupt.as_ref(), index);
        }
    }

    /// Raise the interrupt of queue `index` for the requests it completed,
    /// unless the driver suppressed it.
    fn notify_used(&mut self, mem: &GuestMemory, interrupt: &dyn VirtioInterrupt, index: usize) {
        let notified = self.queues.get_mut(index).is_some_and(|q| {
            q.needs_notification(mem).unwrap_or(false)
                && (q.event_idx_enabled()
                    || mem
                        .load::<u16>(
                            GuestAddress(q.avail_ring()),
                            std::sync::atomic::Ordering::Relaxed,
                        )
                        .is_ok_and(|flags| u16::from_le(flags) & AVAIL_F_NO_INTERRUPT == 0))
        });
        if notified {
            interrupt.notify_queue(index as u16);
        }
    }

    /// Serve one request of queue `index` under the worker, where a flush
    /// syncs on a thread of its own (card #1625): the head and the bytes
    /// written of a request that is done now, or `None` for one that waits
    /// (a flush in flight, or a request behind one).
    fn take_request(
        &mut self,
        mem: &GuestMemory,
        index: usize,
        chain: Chain,
    ) -> Option<(u16, usize)> {
        let kind = request_kind(mem, &chain);
        let waits = self.flushing.as_ref().is_some_and(|flushing| {
            // Beside the sync of a flush that a reset gave up, the image takes
            // everything but the next flush.
            !matches!(kind, Some(T_IN | T_GET_ID))
                && (!flushing.chains.is_empty() || kind == Some(T_FLUSH))
        });
        if waits {
            self.held.push_back((index, chain));
            return None;
        }
        if kind == Some(T_FLUSH) {
            let status = self.start_flush(vec![(index, chain.clone())])?;
            let head = chain.head_index();
            return Some((head, finish_request(mem, chain, status)));
        }
        let head = chain.head_index();
        let table = self.queues[index].desc_table();
        let size = self.queues[index].size();
        Some((head, self.handle_chain(mem, chain, table, size)))
    }

    /// Start one flush for the flush requests of `chains`: `None` when its
    /// sync went to a thread of its own, else the status that they all get
    /// now. The caller still holds every request: on `None` they are the
    /// flush's, and the caller drops its copies.
    fn start_flush(&mut self, chains: Vec<(usize, Chain)>) -> Option<u8> {
        let queue = chains.first().map_or(0, |(queue, _)| *queue);
        self.sync_errors.started(false);
        match self.disk.flush_start() {
            Ok(vmlab_disk::FlushStep::Sync(job)) => {
                self.flushing = Some(Flushing {
                    chains,
                    result: Arc::default(),
                    thread: None,
                });
                self.run_sync(job, queue);
                None
            }
            Ok(vmlab_disk::FlushStep::Done) => Some(self.flush_status(true)),
            Err(_) => Some(self.flush_status(false)),
        }
    }

    /// The status of a flush whose sync ended ([`SyncErrors`]).
    fn flush_status(&mut self, synced: bool) -> u8 {
        if self.sync_errors.ended(synced, true) {
            S_OK
        } else {
            S_IOERR
        }
    }

    /// Sync the image here, for a flush or for a write that must be durable:
    /// whether the request succeeds.
    fn sync(&mut self, flush: bool) -> bool {
        // The sync that a reset gave up can take the error of this one. Its
        // result is counted here, and an `Ok` stays in its place: a flush
        // can wait behind it, which `advance_flush` starts on its kick.
        if let Some(flushing) = self.flushing.as_mut().filter(|f| f.chains.is_empty()) {
            if let Some(thread) = flushing.thread.take() {
                let _ = thread.join();
            }
            let synced = matches!(flushing.result.lock().replace(Ok(())), Some(Ok(())));
            self.sync_errors.ended(synced, false);
        }
        self.sync_errors.started(false);
        let synced = self.disk.flush().is_ok();
        self.sync_errors.ended(synced, flush)
    }

    /// Run the sync of the flush in flight on a thread of its own, which
    /// kicks `queue` when the sync returned. Where no thread starts, it
    /// runs here.
    fn run_sync(&mut self, job: vmlab_disk::SyncJob, queue: usize) {
        let Some(flushing) = self.flushing.as_mut() else {
            return;
        };
        let result = flushing.result.clone();
        let wake = self.wake.clone();
        let job = Arc::new(parking_lot::Mutex::new(Some(job)));
        let run = {
            let job = job.clone();
            move || {
                if let Some(job) = job.lock().take() {
                    *result.lock() = Some(job.run());
                }
                if let Some(wake) = wake {
                    wake(queue as u16);
                }
            }
        };
        match std::thread::Builder::new()
            .name(format!("{}-flush", self.id))
            .spawn(run)
        {
            Ok(thread) => flushing.thread = Some(thread),
            Err(_) => {
                if let Some(job) = job.lock().take() {
                    *flushing.result.lock() = Some(job.run());
                }
            }
        }
    }

    /// Take the flush in flight on when its sync returned, or, with
    /// `wait`, once it returns: its next step, or its end, after which the
    /// held requests are served in order up to the next flush. Every queue
    /// that completed a request gets its interrupt.
    fn advance_flush(&mut self, mem: &GuestMemory, interrupt: &dyn VirtioInterrupt, wait: bool) {
        let mut completed: Vec<usize> = Vec::new();
        while let Some(flushing) = self.flushing.as_mut() {
            if wait && let Some(thread) = flushing.thread.take() {
                let _ = thread.join();
            }
            let Some(synced) = flushing.result.lock().take() else {
                break;
            };
            flushing.thread = None;
            let given_up = flushing.chains.is_empty();
            let status = match synced
                .map_err(vmlab_disk::Error::from)
                .and_then(|()| match given_up {
                    // The image may have changed since: its steps end here.
                    true => Ok(vmlab_disk::FlushStep::Done),
                    false => self.disk.flush_continue(),
                }) {
                result if given_up => {
                    self.sync_errors.ended(result.is_ok(), false);
                    S_OK
                }
                Ok(vmlab_disk::FlushStep::Sync(job)) => {
                    let queue = self.flushing.as_ref().map_or(0, |f| f.chains[0].0);
                    self.run_sync(job, queue);
                    continue;
                }
                Ok(vmlab_disk::FlushStep::Done) => self.flush_status(true),
                Err(_) => self.flush_status(false),
            };
            let chains = self.flushing.take().map(|f| f.chains).unwrap_or_default();
            for (queue, chain) in chains {
                let head = chain.head_index();
                let written = finish_request(mem, chain, status);
                self.complete(mem, queue, head, written, &mut completed);
            }
            // What waited, in ring order, except the flushes: they wait
            // for one flush after the rest, which covers every write that
            // completed before any of them was given (card #1625).
            let mut flushes = Vec::new();
            while let Some((queue, chain)) = self.held.pop_front() {
                if request_kind(mem, &chain) == Some(T_FLUSH) {
                    flushes.push((queue, chain));
                    continue;
                }
                let Some(q) = self.queues.get(queue) else {
                    continue;
                };
                let (table, size) = (q.desc_table(), q.size());
                let head = chain.head_index();
                let written = self.handle_chain(mem, chain, table, size);
                self.complete(mem, queue, head, written, &mut completed);
            }
            if flushes.is_empty() {
                continue;
            }
            if let Some(status) = self.start_flush(flushes.clone()) {
                for (queue, chain) in flushes {
                    let head = chain.head_index();
                    let written = finish_request(mem, chain, status);
                    self.complete(mem, queue, head, written, &mut completed);
                }
            }
        }
        for queue in completed {
            self.notify_used(mem, interrupt, queue);
        }
    }

    /// Put a request of `queue` on its used ring, and the queue in
    /// `completed` once.
    fn complete(
        &mut self,
        mem: &GuestMemory,
        queue: usize,
        head: u16,
        written: usize,
        completed: &mut Vec<usize>,
    ) {
        if let Some(q) = self.queues.get_mut(queue)
            && q.add_used(mem, head, written as u32).is_ok()
            && !completed.contains(&queue)
        {
            completed.push(queue);
        }
    }

    /// Serve one descriptor chain and return the number of bytes written to
    /// the driver-writable descriptors (data plus status byte).
    fn handle_chain(&mut self, mem: &GuestMemory, chain: Chain, table: u64, size: u16) -> usize {
        if let Some(written) = self.read_chain(mem, table, size, chain.head_index()) {
            return written;
        }
        let mut reader = match chain.clone().reader(mem) {
            Ok(r) => r,
            Err(_) => return 0,
        };
        let header: ReqHeader = match reader.read_obj() {
            Ok(h) => h,
            Err(_) => return 0, // not even a header: nothing to answer on
        };
        let mut writer = match chain.writer(mem) {
            Ok(w) => w,
            Err(_) => return 0,
        };

        let kind = header.kind.to_native() & !T_BARRIER;
        let sector = header.sector.to_native();
        let status = match kind {
            T_IN => self.read(sector, &mut writer),
            T_OUT => {
                self.sync_errors.wrote();
                match self.write(sector, &mut reader, &mut writer) {
                    // A driver without VIRTIO_BLK_F_FLUSH takes every
                    // completed write for stable (VIRTIO 1.2 5.2.6.2).
                    S_OK if self.acked_features & F_FLUSH == 0 && !self.sync(false) => S_IOERR,
                    status => status,
                }
            }
            T_FLUSH => match self.sync(true) {
                true => S_OK,
                false => S_IOERR,
            },
            T_GET_ID => match writer.write_all(&self.serial) {
                Ok(()) => S_OK,
                Err(_) => S_IOERR,
            },
            T_DISCARD => self.discard(&mut reader),
            _ => S_UNSUPP,
        };
        write_status(&mut writer, status)
    }

    /// Read requests normally have one header followed by writable buffers.
    /// Walk that layout once and combine adjacent guest ranges before address
    /// translation. Other layouts retain the scatter-gather reader/writer path.
    fn read_chain(&mut self, mem: &GuestMemory, table: u64, size: u16, head: u16) -> Option<usize> {
        let access = GuestAccess {
            mem,
            region: Cell::new(None),
        };
        let table_slice = access.slice(
            GuestAddress(table),
            usize::from(size) * size_of::<Descriptor>(),
        );
        let mut descriptors = ReadDescriptors {
            access,
            table: GuestAddress(table),
            table_slice,
            entries: size,
            index: head,
            remaining: size,
            bytes: 0,
            indirect_allowed: self.acked_features & F_RING_INDIRECT_DESC != 0,
            indirect: false,
            finished: false,
        };
        let first = match descriptors.next() {
            Ok(first) => first?,
            Err(()) => return Some(0),
        };
        if first.is_write_only() || first.len() as usize != size_of::<ReqHeader>() {
            return None;
        }
        let header: ReqHeader = descriptors.access.object(first.addr())?;
        if header.kind.to_native() & !T_BARRIER != T_IN {
            return None;
        }
        self.read_ranges.clear();
        let mut total = 0usize;
        loop {
            let desc = match descriptors.next() {
                Ok(Some(desc)) => desc,
                Ok(None) => break,
                Err(()) => return Some(0),
            };
            if !desc.is_write_only() {
                return None;
            }
            let len = desc.len() as usize;
            total = total.checked_add(len)?;
            if len == 0 {
                continue;
            }
            if let Some((address, count)) = self.read_ranges.last_mut()
                && address.checked_add(*count as u64) == Some(desc.addr())
            {
                *count += len;
            } else {
                self.read_ranges.push((desc.addr(), len));
            }
        }
        // A truncated descriptor walk or an invalid range must not cause disk
        // I/O or a partial guest write. Keep validation ahead of the transfer.
        if self.read_ranges.iter().any(|&(address, len)| {
            descriptors.access.slice(address, len).is_none() && !mem.check_range(address, len)
        }) {
            return Some(0);
        }
        let &(last, len) = self.read_ranges.last()?;
        let status_address = last.checked_add((len - 1) as u64)?;
        let data_len = total - 1;
        let offset = header.sector.to_native().checked_mul(SECTOR_SIZE);
        let valid = data_len != 0
            && offset
                .and_then(|offset| offset.checked_add(data_len as u64))
                .is_some_and(|end| end <= self.disk.size());
        let status = if !valid {
            S_IOERR
        } else {
            let mut target = GuestReadTarget {
                access: descriptors.access,
                ranges: &self.read_ranges,
                index: 0,
                offset: 0,
                remaining: data_len,
            };
            if self
                .disk
                .read_into(offset.unwrap(), data_len, &mut target)
                .is_ok()
            {
                S_OK
            } else {
                S_IOERR
            }
        };
        let written = if status == S_OK { data_len } else { 0 };
        Some(written + usize::from(mem.write_obj(status, status_address).is_ok()))
    }

    /// `VIRTIO_BLK_T_IN`: fill the driver-writable descriptors from the
    /// image.
    fn read(&mut self, sector: u64, writer: &mut virtio_queue::Writer<'_, Hook<'_>>) -> u8 {
        let Some(offset) = sector.checked_mul(SECTOR_SIZE) else {
            return S_IOERR;
        };
        // One byte at the end of the writable descriptors is the status.
        let data_len = writer.available_bytes().saturating_sub(1);
        if data_len == 0 {
            return S_IOERR;
        }
        let Some(end) = offset.checked_add(data_len as u64) else {
            return S_IOERR;
        };
        if end > self.disk.size() {
            return S_IOERR; // out of range
        }
        // The range fits the image, which bounds the request but not the
        // memory it would take whole: move it a piece at a time.
        self.io_buffer.resize(data_len.min(IO_CHUNK), 0);
        let mut done = 0;
        while done < data_len {
            let piece = &mut self.io_buffer[..(data_len - done).min(IO_CHUNK)];
            if self.disk.read_at(offset + done as u64, piece).is_err()
                || writer.write_all(piece).is_err()
            {
                return S_IOERR;
            }
            done += piece.len();
        }
        S_OK
    }

    /// `VIRTIO_BLK_T_OUT`: drain the driver-readable descriptors into the
    /// image.
    fn write(
        &mut self,
        sector: u64,
        reader: &mut virtio_queue::Reader<'_, Hook<'_>>,
        writer: &mut virtio_queue::Writer<'_, Hook<'_>>,
    ) -> u8 {
        if self.disk.read_only() {
            return S_IOERR;
        }
        let Some(offset) = sector.checked_mul(SECTOR_SIZE) else {
            return S_IOERR;
        };
        // Nothing is copied before the range check: the guest picks the
        // length of the chain, and it may be far more than the image holds.
        let data_len = reader.available_bytes();
        if !offset
            .checked_add(data_len as u64)
            .is_some_and(|end| end <= self.disk.size())
        {
            return S_IOERR; // out of range
        }
        self.io_buffer.resize(data_len.min(IO_CHUNK), 0);
        let mut done = 0;
        while done < data_len {
            let piece = &mut self.io_buffer[..(data_len - done).min(IO_CHUNK)];
            if reader.read_exact(piece).is_err()
                || self.disk.write_at(offset + done as u64, piece).is_err()
            {
                return S_IOERR;
            }
            done += piece.len();
        }
        // The response consumes no writable bytes beyond the status.
        let _ = writer;
        S_OK
    }

    /// `VIRTIO_BLK_T_DISCARD`: one 16-byte range per segment, and no more
    /// segments than `max_discard_seg` advertises.
    fn discard(&mut self, reader: &mut virtio_queue::Reader<'_, Hook<'_>>) -> u8 {
        if self.features & self.acked_features & F_DISCARD == 0 {
            return S_UNSUPP;
        }
        // The guest picks the readable length of the chain, and descriptors
        // may alias one buffer, so that length is no bound on the ranges.
        // Refuse the whole request before any range reaches the image: each
        // one is a call into it, made under the device lock.
        if reader.available_bytes() > MAX_DISCARD_SEG as usize * size_of::<DiscardRange>() {
            return S_UNSUPP;
        }
        while reader.available_bytes() > 0 {
            let range: DiscardRange = match reader.read_obj() {
                Ok(r) => r,
                Err(_) => return S_IOERR,
            };
            let sector = range.sector.to_native();
            let sectors = range.num_sectors.to_native() as u64;
            let (Some(offset), Some(len)) = (
                sector.checked_mul(SECTOR_SIZE),
                sectors.checked_mul(SECTOR_SIZE),
            ) else {
                return S_IOERR;
            };
            if !offset
                .checked_add(len)
                .is_some_and(|end| end <= self.disk.size())
            {
                return S_IOERR;
            }
            if self.disk.discard(offset, len).is_err() {
                return S_IOERR;
            }
        }
        S_OK
    }
}

impl VirtioDevice for Block {
    fn device_type(&self) -> u32 {
        VIRTIO_ID_BLOCK
    }

    fn queue_max_sizes(&self) -> &[u16] {
        &self.queue_sizes
    }

    fn features(&self) -> u64 {
        self.features
    }

    fn ack_features(&mut self, features: u64) {
        // Set semantics: the transport hands over the whole negotiated set.
        self.acked_features = features & self.features;
    }

    fn config_len(&self) -> u64 {
        CONFIG_LEN as u64
    }

    fn read_config(&self, offset: u64, data: &mut [u8]) {
        if offset >= CONFIG_LEN as u64 {
            data.fill(0);
            return;
        }
        let start = offset as usize;
        let end = (start + data.len()).min(CONFIG_LEN);
        data[..end - start].copy_from_slice(&self.config[start..end]);
        data[end - start..].fill(0);
    }

    fn write_config(&mut self, _offset: u64, _data: &[u8]) {
        // The block configuration is read-only; VIRTIO_BLK_F_CONFIG_WCE is
        // not advertised.
    }

    fn activate(
        &mut self,
        mem: GuestMemory,
        interrupt: Arc<dyn VirtioInterrupt>,
        mut queues: Vec<Queue>,
    ) -> Result<(), DeviceError> {
        if let Some(restored) = self.pending_queues.take() {
            queues = restored;
        }
        self.mem = Some(Arc::new(mem));
        self.interrupt = Some(interrupt);
        self.queues = queues;
        Ok(())
    }

    fn queue_notify(&mut self, index: u16) {
        self.process_queue(index as usize);
    }

    fn set_queue_wake(&mut self, wake: QueueWake) {
        self.wake = Some(wake);
    }

    fn reset(&mut self) {
        self.acked_features = 0;
        self.mem = None;
        self.interrupt = None;
        self.queues.clear();
        self.pending_queues = None;
        // A sync that still runs touches no guest memory. The next flush
        // waits for it, and reports it when it fails.
        if let Some(flushing) = &mut self.flushing {
            flushing.chains.clear();
        }
        self.held.clear();
    }
}

/// Snapshot layout: magic, version, acked features, queue count, then one
/// queue-state blob per queue. The transport restores the driver-written
/// configuration; the device restores its live ring positions.
impl Snapshot for Block {
    /// A flush in flight ends here, its sync awaited, with the requests
    /// held behind it: a snapshot holds no request that left the ring
    /// without reaching the used ring.
    fn quiesce(&mut self) {
        if let (Some(mem), Some(interrupt)) = (self.mem.clone(), self.interrupt.clone()) {
            self.advance_flush(&mem, interrupt.as_ref(), true);
        }
    }

    fn state_id(&self) -> String {
        self.id.clone()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        let mut out = Vec::with_capacity(15 + self.queues.len() * QUEUE_STATE_BYTES);
        out.extend_from_slice(&SNAPSHOT_MAGIC.to_le_bytes());
        out.push(1); // format version
        out.extend_from_slice(&self.acked_features.to_le_bytes());
        out.extend_from_slice(&(self.queues.len() as u16).to_le_bytes());
        for q in &self.queues {
            let s = q.state();
            out.extend_from_slice(&s.max_size.to_le_bytes());
            out.extend_from_slice(&s.next_avail.to_le_bytes());
            out.extend_from_slice(&s.next_used.to_le_bytes());
            out.extend_from_slice(&(s.event_idx_enabled as u8).to_le_bytes());
            out.extend_from_slice(&s.size.to_le_bytes());
            out.extend_from_slice(&(s.ready as u8).to_le_bytes());
            out.extend_from_slice(&s.desc_table.to_le_bytes());
            out.extend_from_slice(&s.avail_ring.to_le_bytes());
            out.extend_from_slice(&s.used_ring.to_le_bytes());
        }
        Ok(out)
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        let bad = || DeviceError::State(format!("{}: bad block state", self.id));
        if state.len() < 15 || u32::from_le_bytes(state[0..4].try_into().unwrap()) != SNAPSHOT_MAGIC
        {
            return Err(bad());
        }
        if state[4] != 1 {
            return Err(DeviceError::State(format!(
                "{}: block state version {} is not 1",
                self.id, state[4]
            )));
        }
        let acked = u64::from_le_bytes(state[5..13].try_into().unwrap());
        let n = u16::from_le_bytes(state[13..15].try_into().unwrap()) as usize;
        if state.len() != 15 + n * QUEUE_STATE_BYTES {
            return Err(bad());
        }
        let mut states = Vec::with_capacity(n);
        for i in 0..n {
            let b = &state[15 + i * QUEUE_STATE_BYTES..];
            let u16at = |k: usize| -> Result<u16, DeviceError> {
                b[k..k + 2]
                    .try_into()
                    .map(u16::from_le_bytes)
                    .map_err(|_| bad())
            };
            let u64at = |k: usize| -> Result<u64, DeviceError> {
                b[k..k + 8]
                    .try_into()
                    .map(u64::from_le_bytes)
                    .map_err(|_| bad())
            };
            states.push(virtio_queue::QueueState {
                max_size: u16at(0)?,
                next_avail: u16at(2)?,
                next_used: u16at(4)?,
                event_idx_enabled: b[6] != 0,
                size: u16at(7)?,
                ready: b[9] != 0,
                desc_table: u64at(10)?,
                avail_ring: u64at(18)?,
                used_ring: u64at(26)?,
            });
        }
        // An inactive block device saves no queues.
        let queues = if states.is_empty() && self.mem.is_none() {
            Vec::new()
        } else {
            crate::virtio::restore_queues(states, &self.queue_sizes)?
        };
        self.acked_features = acked & self.features;
        self.flushing = None;
        self.held.clear();
        if self.mem.is_some() {
            self.queues = queues;
        } else {
            self.pending_queues = (!queues.is_empty()).then_some(queues);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use parking_lot::Mutex;
    use vm_memory::{Bytes, GuestAddress, Le16, Le32, Le64};

    use super::*;
    use crate::virtio::testing::MemDisk;
    use crate::{Snapshot, VirtioDevice, VirtioInterrupt};

    /// A transport stand-in that records queue notifications.
    #[derive(Default)]
    struct RecInterrupt {
        notifies: Mutex<Vec<u16>>,
    }

    impl VirtioInterrupt for RecInterrupt {
        fn notify_queue(&self, queue: u16) {
            self.notifies.lock().push(queue);
        }
        fn notify_config(&self) {}
    }

    /// Driver-side descriptor flags (VIRTIO 1.2 §2.6.5).
    const NEXT: u16 = 1;
    const WRITE: u16 = 2;

    /// One vring descriptor, in wire layout.
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Desc {
        addr: Le64,
        len: Le32,
        flags: Le16,
        next: Le16,
    }

    /// SAFETY: the struct is four fixed-width little-endian fields with no
    /// padding, so any byte pattern is a valid value.
    unsafe impl ByteValued for Desc {}

    fn desc(addr: u64, len: u32, flags: u16, next: u16) -> Desc {
        Desc {
            addr: Le64::from(addr),
            len: Le32::from(len),
            flags: Le16::from(flags),
            next: Le16::from(next),
        }
    }

    /// An activated block device with a 16-entry queue at fixed guest
    /// addresses, plus the memory the "driver" builds chains in.
    struct Fixture {
        block: Block,
        mem: GuestMemory,
        desc: u64,
        avail: u64,
        used: u64,
        buf: u64,
        headers: u64,
        interrupt: Arc<RecInterrupt>,
        submitted: u16,
    }

    impl Fixture {
        fn new(disk: Box<dyn vmlab_disk::DiskImage>) -> Self {
            Self::with_block(Block::new("virtio-blk@test", disk))
        }

        fn with_block(block: Block) -> Self {
            let mem = GuestMemory::from_ranges(&[(GuestAddress(0), 1 << 20)]).unwrap();
            let interrupt = Arc::new(RecInterrupt::default());
            let mut fixture = Self {
                block,
                mem,
                desc: 0x1000,
                avail: 0x2000,
                used: 0x3000,
                buf: 0x4000,
                headers: 0x5000,
                interrupt,
                submitted: 0,
            };
            fixture.reactivate();
            fixture
        }

        /// What a driver does after a reset: its features and an empty queue.
        fn reactivate(&mut self) {
            let Self {
                block,
                mem,
                interrupt,
                ..
            } = self;
            for ring in [0x2000u64, 0x3000] {
                mem.write_slice(&[0; 0x100], GuestAddress(ring)).unwrap();
            }
            block.ack_features(block.features());
            let mut q = Queue::new(QUEUE_MAX_SIZE).unwrap();
            q.set_size(16);
            q.set_desc_table_address(Some(0x1000), Some(0));
            q.set_avail_ring_address(Some(0x2000), Some(0));
            q.set_used_ring_address(Some(0x3000), Some(0));
            q.set_event_idx(true);
            q.set_ready(true);
            assert!(q.is_valid(mem));
            block
                .activate(
                    mem.clone(),
                    interrupt.clone() as Arc<dyn VirtioInterrupt>,
                    vec![q],
                )
                .unwrap();
        }

        fn write_desc(&self, i: u16, d: Desc) {
            self.mem
                .write_obj(d, GuestAddress(self.desc + (i as u64) * 16))
                .unwrap();
        }

        fn put_header(&self, kind: u32, sector: u64) {
            self.mem
                .write_obj(
                    ReqHeader {
                        kind: Le32::from(kind),
                        reserved: Le32::from(0),
                        sector: Le64::from(sector),
                    },
                    GuestAddress(self.headers),
                )
                .unwrap();
        }

        /// Header (readable) -> data at `buf` -> status byte at `buf+0x800`.
        fn chain_hdr_data_status(&self, data_len: u32, data_writable: bool) {
            self.write_desc(0, desc(self.headers, 16, NEXT, 1));
            let data_flags = NEXT | if data_writable { WRITE } else { 0 };
            self.write_desc(1, desc(self.buf, data_len, data_flags, 2));
            self.write_desc(2, desc(self.buf + 0x800, 1, WRITE, 0));
        }

        /// Header (readable) -> status byte (writable) only.
        fn chain_hdr_status(&self) {
            self.write_desc(0, desc(self.headers, 16, NEXT, 1));
            self.write_desc(1, desc(self.buf + 0x800, 1, WRITE, 0));
        }

        /// Put `head` in the avail ring and update the index; slot 0.
        fn submit(&mut self, head: u16) {
            self.submitted += 1;
            self.submit_at(head, 0, self.submitted);
        }

        /// Put `head` in avail slot `slot`, set avail idx to `idx`.
        fn submit_at(&mut self, head: u16, slot: u16, idx: u16) {
            self.mem
                .write_obj(
                    Le16::from(head),
                    GuestAddress(self.avail + 4 + (slot as u64) * 2),
                )
                .unwrap();
            self.mem
                .write_obj(Le16::from(idx), GuestAddress(self.avail + 2))
                .unwrap();
            self.block.queue_notify(0);
        }

        /// Used-ring state: (idx, ring[slot].id, ring[slot].len).
        fn used_slot(&self, slot: u64) -> (u16, u16, u32) {
            let idx = self
                .mem
                .read_obj::<Le16>(GuestAddress(self.used + 2))
                .unwrap();
            let id = self
                .mem
                .read_obj::<Le16>(GuestAddress(self.used + 4 + slot * 8))
                .unwrap();
            let len = self
                .mem
                .read_obj::<Le32>(GuestAddress(self.used + 8 + slot * 8))
                .unwrap();
            (idx.to_native(), id.to_native(), len.to_native())
        }

        fn status(&self) -> u8 {
            self.mem.read_obj(GuestAddress(self.buf + 0x800)).unwrap()
        }
    }

    fn sector_content(i: u64) -> Vec<u8> {
        (0..512).map(|j| ((i * 512 + j) % 251) as u8).collect()
    }

    #[test]
    fn avail_idx_far_ahead_does_not_spin() {
        let f = Fixture::new(Box::new(MemDisk::new(4096)));
        f.mem
            .write_obj(Le16::from(0x8000u16), GuestAddress(f.avail + 2))
            .unwrap();
        let mut block = f.block;
        let returned = crate::virtio::testing::returns_in_time(move || block.queue_notify(0));
        assert!(returned.is_some(), "queue_notify spins on a broken ring");
        assert_eq!(f.mem.read_obj::<u16>(GuestAddress(f.used + 2)).unwrap(), 0);
        assert!(f.interrupt.notifies.lock().is_empty());
    }

    /// An available ring at guest address 0, where the transport leaves it
    /// when the driver writes an unaligned address: the queue library takes
    /// no chain from it while its index shows one, and a kick returns
    /// (found by the `virtio_blk` fuzz target, card #2562).
    #[test]
    fn an_avail_ring_at_address_zero_does_not_spin() {
        let mem = GuestMemory::from_ranges(&[(GuestAddress(0), 1 << 20)]).unwrap();
        let mut block = Block::new("virtio-blk@test", Box::new(MemDisk::new(4096)));
        block.ack_features(block.features());
        let mut q = Queue::new(QUEUE_MAX_SIZE).unwrap();
        q.set_size(16);
        q.set_desc_table_address(Some(0x1000), Some(0));
        // Unaligned: refused, so the ring stays at its default of 0.
        q.set_avail_ring_address(Some(0x2001), Some(0));
        q.set_used_ring_address(Some(0x3000), Some(0));
        q.set_ready(true);
        assert_eq!(q.avail_ring(), 0);
        assert!(q.is_valid(&mem));
        // One buffer waiting, by the index at address 2.
        mem.write_obj(Le16::from(1u16), GuestAddress(2)).unwrap();
        let interrupt = Arc::new(RecInterrupt::default());
        block
            .activate(
                mem.clone(),
                interrupt.clone() as Arc<dyn VirtioInterrupt>,
                vec![q],
            )
            .unwrap();
        let returned = crate::virtio::testing::returns_in_time(move || block.queue_notify(0));
        assert!(
            returned.is_some(),
            "queue_notify spins on a ring at address 0"
        );
        assert_eq!(mem.read_obj::<u16>(GuestAddress(0x3002)).unwrap(), 0);
        assert!(interrupt.notifies.lock().is_empty());
    }

    #[test]
    fn file_reads_fill_fragmented_guest_targets_across_batches_and_report_eof() {
        use vmlab_disk::ReadTarget;

        let mem = GuestMemory::from_ranges(&[(GuestAddress(0), 1 << 20)]).unwrap();
        let ranges: Vec<_> = (0..300)
            .map(|i| (GuestAddress(0x10000 + i * 2048), 512))
            .collect();
        let content: Vec<_> = (0..300 * 512 + 7).map(|i| (i % 251) as u8).collect();
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(&content).unwrap();
        let mut target = GuestReadTarget {
            access: GuestAccess {
                mem: &mem,
                region: Cell::new(None),
            },
            ranges: &ranges,
            index: 0,
            offset: 0,
            remaining: 300 * 512,
        };
        target.read_file(&file, 7, 300 * 512).unwrap();
        assert_eq!(target.remaining, 0);
        for (i, &(address, len)) in ranges.iter().enumerate() {
            let mut received = vec![0; len];
            mem.read_slice(&mut received, address).unwrap();
            assert_eq!(&received, &content[7 + i * 512..7 + (i + 1) * 512]);
        }
        file.set_len(7).unwrap();
        target.index = 0;
        target.offset = 0;
        target.remaining = 512;
        assert!(target.read_file(&file, 0, 512).is_err());
    }

    #[test]
    fn zero_reads_preserve_unrequested_data_and_the_status_byte() {
        use vmlab_disk::ReadTarget;

        let mem = GuestMemory::from_ranges(&[
            (GuestAddress(0), 0x10000),
            (GuestAddress(0x10000), 0x10000),
        ])
        .unwrap();
        let ranges = [(GuestAddress(0xff00), 512), (GuestAddress(0x18000), 1025)];
        for &(address, len) in &ranges {
            mem.write_slice(&vec![0xa5; len], address).unwrap();
        }
        let mut target = GuestReadTarget {
            access: GuestAccess {
                mem: &mem,
                region: Cell::new(None),
            },
            ranges: &ranges,
            index: 0,
            offset: 0,
            remaining: 1536,
        };
        target.zero(768).unwrap();
        assert_eq!(target.remaining, 768);
        let mut received = [1; 512];
        mem.read_slice(&mut received, ranges[0].0).unwrap();
        assert_eq!(received, [0; 512]);
        let mut received = [1; 1025];
        mem.read_slice(&mut received, ranges[1].0).unwrap();
        assert_eq!(&received[..256], &[0; 256]);
        assert_eq!(&received[256..], &[0xa5; 769]);
    }

    #[test]
    #[ignore = "diagnostic: compare zero filling over 4 GiB of guest writes per path"]
    fn zero_fill_throughput() {
        use vmlab_disk::ReadTarget;

        struct Buffered<'a>(GuestReadTarget<'a, 'a>);
        impl ReadTarget for Buffered<'_> {
            fn write_all(&mut self, bytes: &[u8]) -> vmlab_disk::Result<()> {
                self.0.write_all(bytes)
            }
        }
        const LEN: usize = 256 << 20;
        const REPEATS: usize = 16;
        let mem = GuestMemory::from_ranges(&[(GuestAddress(0), LEN)]).unwrap();
        let ranges = [(GuestAddress(0), LEN)];
        let target = || GuestReadTarget {
            access: GuestAccess {
                mem: &mem,
                region: Cell::new(None),
            },
            ranges: &ranges,
            index: 0,
            offset: 0,
            remaining: LEN,
        };
        target().zero(LEN).unwrap();
        for direct in [false, true] {
            let started = std::time::Instant::now();
            for _ in 0..REPEATS {
                if direct {
                    target().zero(LEN).unwrap();
                } else {
                    Buffered(target()).zero(LEN).unwrap();
                }
            }
            let seconds = started.elapsed().as_secs_f64();
            eprintln!(
                "zero fill direct={direct}: {:.2} MiB/s ({seconds:.6}s)",
                (LEN * REPEATS / 1048576) as f64 / seconds
            );
            let mut check = [1; 65536];
            for offset in (0..LEN).step_by(check.len()) {
                mem.read_slice(&mut check, GuestAddress(offset as u64))
                    .unwrap();
                assert!(check.iter().all(|byte| *byte == 0));
            }
        }
    }

    #[test]
    fn read_walker_rejects_cycles_nested_and_unnegotiated_indirect_tables() {
        for malformed in 0..5 {
            let mut f = Fixture::new(Box::new(MemDisk::new(64 * 1024)));
            f.put_header(T_IN, 2);
            f.chain_hdr_data_status(512, true);
            match malformed {
                0 => f.write_desc(1, desc(f.buf, 512, NEXT | WRITE, 1)),
                1 => f.write_desc(1, desc(f.buf, 512, NEXT | WRITE, 16)),
                2 => {
                    f.write_desc(0, desc(0x8000, 16, 4, 0));
                    f.mem
                        .write_obj(desc(0x9000, 16, 4, 0), GuestAddress(0x8000))
                        .unwrap();
                }
                3 => f.write_desc(0, desc(0x8000, 17, 4, 0)),
                4 => {
                    f.block.acked_features &= !F_RING_INDIRECT_DESC;
                    f.write_desc(0, desc(0x8000, 16, 4, 0));
                }
                _ => unreachable!(),
            }
            f.mem
                .write_obj(0xa5u8, GuestAddress(f.buf + 0x800))
                .unwrap();
            f.submit(0);
            assert_eq!(f.used_slot(0), (1, 0, 0));
            assert_eq!(f.status(), 0xa5);
        }
    }

    #[test]
    fn advertises_scatter_gather_requests() {
        let block = Block::new("segments", Box::new(MemDisk::new(64 * 1024)));
        assert_ne!(block.features() & (1 << 2), 0);
        assert_ne!(block.features() & (1 << 28), 0);
        let mut max = [0; 4];
        block.read_config(12, &mut max);
        assert_eq!(u32::from_le_bytes(max), u32::from(QUEUE_MAX_SIZE - 2));
    }

    #[test]
    fn scatter_gather_reads_and_writes_preserve_data_and_status() {
        for kind in [T_IN, T_OUT] {
            let disk = MemDisk::new(64 * 1024);
            let content = disk.content();
            let mut f = Fixture::new(Box::new(disk));
            let payload: Vec<u8> = (0..12288).map(|i| (i % 239) as u8).collect();
            if kind == T_IN {
                content.lock()[1024..1024 + payload.len()].copy_from_slice(&payload);
            } else {
                f.mem
                    .write_slice(&payload[..8192], GuestAddress(0x10000))
                    .unwrap();
                f.mem
                    .write_slice(&payload[8192..], GuestAddress(0x30000))
                    .unwrap();
            }
            f.put_header(kind, 2);
            let flags = NEXT | if kind == T_IN { WRITE } else { 0 };
            f.write_desc(0, desc(f.headers, 16, NEXT, 1));
            f.write_desc(1, desc(0x10000, 8192, flags, 2));
            f.write_desc(2, desc(0x30000, 4096, flags, 3));
            f.write_desc(3, desc(f.buf + 0x800, 1, WRITE, 0));
            f.submit(0);
            assert_eq!(f.status(), S_OK);
            if kind == T_IN {
                let mut received = vec![0; payload.len()];
                f.mem
                    .read_slice(&mut received[..8192], GuestAddress(0x10000))
                    .unwrap();
                f.mem
                    .read_slice(&mut received[8192..], GuestAddress(0x30000))
                    .unwrap();
                assert_eq!(received, payload);
                assert_eq!(f.used_slot(0), (1, 0, 12289));
            } else {
                assert_eq!(&content.lock()[1024..1024 + payload.len()], &payload);
                assert_eq!(f.used_slot(0), (1, 0, 1));
            }
        }
    }

    #[test]
    fn reads_reuse_guest_ranges_without_exposing_previous_data() {
        let mut f = Fixture::new(Box::new(MemDisk::new(64 * 1024)));
        f.put_header(T_IN, 2);
        f.chain_hdr_data_status(1024, true);
        f.submit(0);
        let allocation = f.block.read_ranges.as_ptr();
        f.put_header(T_IN, 3);
        f.chain_hdr_data_status(512, true);
        f.submit_at(0, 1, 2);
        assert_eq!(f.status(), S_OK);
        assert_eq!(f.block.read_ranges.as_ptr(), allocation);
        assert!(f.block.io_buffer.is_empty());
        let mut received = [0; 512];
        f.mem
            .read_slice(&mut received, GuestAddress(f.buf))
            .unwrap();
        assert_eq!(&received, sector_content(3).as_slice());
    }

    #[test]
    fn indirect_reads_coalesce_maximum_segments_and_reuse_ranges() {
        let mut f = Fixture::new(Box::new(MemDisk::new(1 << 20)));
        f.block.queues[0].set_size(QUEUE_MAX_SIZE);
        let table = 0x8000;
        let start = 0x10000;
        let payload_len = usize::from(QUEUE_MAX_SIZE - 2) * 512;
        f.put_header(T_IN, 0);
        f.write_desc(0, desc(table, u32::from(QUEUE_MAX_SIZE) * 16, 4, 0));
        f.mem
            .write_obj(desc(f.headers, 16, NEXT, 1), GuestAddress(table))
            .unwrap();
        for i in 1..QUEUE_MAX_SIZE - 1 {
            f.mem
                .write_obj(
                    desc(start + u64::from(i - 1) * 512, 512, NEXT | WRITE, i + 1),
                    GuestAddress(table + u64::from(i) * 16),
                )
                .unwrap();
        }
        f.mem
            .write_obj(
                desc(start + payload_len as u64, 1, WRITE, 0),
                GuestAddress(table + u64::from(QUEUE_MAX_SIZE - 1) * 16),
            )
            .unwrap();
        let mut allocation = None;
        for slot in 0..2 {
            f.submit_at(0, slot, slot + 1);
            assert_eq!(
                f.used_slot(u64::from(slot)),
                (slot + 1, 0, payload_len as u32 + 1)
            );
            assert_eq!(
                f.block.read_ranges,
                [(GuestAddress(start), payload_len + 1)]
            );
            let current = (f.block.io_buffer.as_ptr(), f.block.read_ranges.as_ptr());
            if let Some(previous) = allocation {
                assert_eq!(current, previous);
            }
            allocation = Some(current);
            let mut received = vec![0; payload_len + 1];
            f.mem
                .read_slice(&mut received, GuestAddress(start))
                .unwrap();
            assert_eq!(received[payload_len], S_OK);
            for (i, byte) in received[..payload_len].iter().enumerate() {
                assert_eq!(*byte, (i % 251) as u8);
            }
        }
    }

    #[test]
    fn reads_support_split_headers_and_packed_status() {
        let mut f = Fixture::new(Box::new(MemDisk::new(64 * 1024)));
        for split in [false, true] {
            f.put_header(T_IN, 2);
            let data_index = if split {
                f.write_desc(0, desc(f.headers, 8, NEXT, 1));
                f.write_desc(1, desc(f.headers + 8, 8, NEXT, 2));
                2
            } else {
                f.write_desc(0, desc(f.headers, 16, NEXT, 1));
                1
            };
            f.write_desc(data_index, desc(f.buf, 513, WRITE, 0));
            let slot = u16::from(split);
            f.submit_at(0, slot, slot + 1);
            assert_eq!(f.used_slot(u64::from(slot)), (slot + 1, 0, 513));
            let mut received = [0; 513];
            f.mem
                .read_slice(&mut received, GuestAddress(f.buf))
                .unwrap();
            assert_eq!(&received[..512], sector_content(2).as_slice());
            assert_eq!(received[512], S_OK);
        }
    }

    #[test]
    fn coalesced_reads_cross_adjacent_memory_regions_but_reject_holes_and_wraps() {
        for (second_region, address, succeeds) in [
            (0x10000, 0xff00, true),
            (0x20000, 0xff00, false),
            (0x10000, u64::MAX - 255, false),
        ] {
            let mut f = Fixture::new(Box::new(MemDisk::new(64 * 1024)));
            f.mem = GuestMemory::from_ranges(&[
                (GuestAddress(0), 0x10000),
                (GuestAddress(second_region), 0x10000),
            ])
            .unwrap();
            f.block.mem = Some(Arc::new(f.mem.clone()));
            f.put_header(T_IN, 2);
            f.write_desc(0, desc(f.headers, 16, NEXT, 1));
            f.write_desc(1, desc(address, 512, NEXT | WRITE, 2));
            f.write_desc(2, desc(f.buf + 0x800, 1, WRITE, 0));
            f.mem
                .write_obj(0xa5u8, GuestAddress(f.buf + 0x800))
                .unwrap();
            f.submit(0);
            if succeeds {
                assert_eq!(f.used_slot(0), (1, 0, 513));
                assert_eq!(f.status(), S_OK);
                let mut received = [0; 512];
                f.mem
                    .read_slice(&mut received, GuestAddress(address))
                    .unwrap();
                assert_eq!(received.as_slice(), sector_content(2));
            } else {
                assert_eq!(f.used_slot(0), (1, 0, 0));
                assert_eq!(f.status(), 0xa5);
                assert!(f.block.io_buffer.is_empty());
            }
        }
    }

    #[test]
    fn polling_legacy_driver_suppresses_completion_interrupts() {
        let mut f = Fixture::new(Box::new(MemDisk::new(64 * 1024)));
        f.block.acked_features &= !F_RING_EVENT_IDX;
        f.block.queues[0].set_event_idx(false);
        f.mem.write_obj(1u16, GuestAddress(f.avail)).unwrap();
        f.put_header(T_IN, 2);
        f.chain_hdr_data_status(512, true);
        f.submit(0);
        assert_eq!(f.status(), S_OK);
        assert_eq!(f.used_slot(0), (1, 0, 513));
        assert!(f.interrupt.notifies.lock().is_empty());
        f.mem.write_obj(0u16, GuestAddress(f.avail)).unwrap();
        f.submit(0);
        assert_eq!(*f.interrupt.notifies.lock(), vec![0]);
    }

    #[test]
    fn event_index_takes_precedence_over_the_legacy_interrupt_flag() {
        let mut f = Fixture::new(Box::new(MemDisk::new(64 * 1024)));
        f.mem.write_obj(1u16, GuestAddress(f.avail)).unwrap();
        f.put_header(T_IN, 2);
        f.chain_hdr_data_status(512, true);
        f.submit(0);
        assert_eq!(*f.interrupt.notifies.lock(), vec![0]);
    }

    #[test]
    fn reads_fill_the_data_buffer() {
        let mut f = Fixture::new(Box::new(MemDisk::new(64 * 1024)));
        f.put_header(T_IN, 2);
        f.chain_hdr_data_status(512, true);
        f.submit(0);
        assert_eq!(f.used_slot(0), (1, 0, 513)); // 512 data + status
        assert_eq!(f.status(), S_OK);
        let mut got = vec![0u8; 512];
        f.mem.read_slice(&mut got, GuestAddress(f.buf)).unwrap();
        assert_eq!(got, sector_content(2));
        assert_eq!(*f.interrupt.notifies.lock(), vec![0]);
    }

    #[test]
    fn writes_reach_the_image() {
        let disk = MemDisk::new(64 * 1024);
        let content = disk.content();
        let mut f = Fixture::new(Box::new(disk));
        f.put_header(T_OUT, 3);
        let payload = [0xA7u8; 512];
        f.mem.write_slice(&payload, GuestAddress(f.buf)).unwrap();
        f.chain_hdr_data_status(512, false);
        f.submit(0);
        assert_eq!(f.status(), S_OK);
        assert_eq!(&content.lock()[3 * 512..4 * 512], &payload);
    }

    #[test]
    fn multiqueue_processes_second_ring_and_restores_its_position() {
        let mut f = Fixture::new(Box::new(MemDisk::new(64 * 1024)));
        let queue = f.block.queues.remove(0);
        f.block.reset();
        f.block = f.block.with_num_queues(2).unwrap();
        assert_eq!(f.block.queue_max_sizes(), &[QUEUE_MAX_SIZE; 2]);
        assert_ne!(f.block.features() & (1 << 12), 0);
        let mut count = [0; 2];
        f.block.read_config(34, &mut count);
        assert_eq!(u16::from_le_bytes(count), 2);
        f.block.ack_features(f.block.features());
        f.block
            .activate(
                f.mem.clone(),
                f.interrupt.clone(),
                vec![Queue::new(QUEUE_MAX_SIZE).unwrap(), queue],
            )
            .unwrap();
        f.put_header(T_FLUSH, 0);
        f.chain_hdr_status();
        f.submit(0);
        assert_eq!(f.used_slot(0).0, 0);
        f.block.queue_notify(1);
        assert_eq!(f.status(), S_OK);
        assert_eq!(f.used_slot(0).0, 1);
        assert_eq!(*f.interrupt.notifies.lock(), vec![1]);
        let saved = f.block.save_state().unwrap();
        f.block.queues[1].set_next_avail(0);
        f.block.restore_state(&saved).unwrap();
        assert_eq!(f.block.queues[1].next_avail(), 1);
        f.block.queue_notify(1);
        assert_eq!(f.used_slot(0).0, 1);
    }

    #[test]
    fn flush_completes_with_status_only() {
        let mut f = Fixture::new(Box::new(MemDisk::new(64 * 1024)));
        f.put_header(T_FLUSH, 0);
        f.chain_hdr_status();
        f.submit(0);
        assert_eq!(f.status(), S_OK);
        assert_eq!(f.used_slot(0), (1, 0, 1));
    }

    /// Answer one `GET_ID` on `f` and give the 20 serial bytes.
    fn get_id(f: &mut Fixture) -> [u8; 20] {
        f.put_header(T_GET_ID, 0);
        f.write_desc(0, desc(f.headers, 16, NEXT, 1));
        f.write_desc(1, desc(f.buf, 20, NEXT | WRITE, 2));
        f.write_desc(2, desc(f.buf + 0x800, 1, WRITE, 0));
        f.submit(0);
        assert_eq!(f.status(), S_OK);
        let mut serial = [0u8; 20];
        f.mem.read_slice(&mut serial, GuestAddress(f.buf)).unwrap();
        serial
    }

    #[test]
    fn get_id_reports_no_serial_unless_given_one() {
        let mut f = Fixture::new(Box::new(MemDisk::new(64 * 1024)));
        assert_eq!(get_id(&mut f), [0u8; 20]);
    }

    /// Two disks given two serials report two serials (GitHub #1026: every
    /// disk used to report the one constant).
    #[test]
    fn get_id_reports_the_serial_of_each_disk() {
        let mut serials = Vec::new();
        for given in ["0000000000000002", "0000000000000003"] {
            let block = Block::new("disk", Box::new(MemDisk::new(64 * 1024)));
            let mut f = Fixture::with_block(block.with_serial(given));
            let serial = get_id(&mut f);
            let mut want = [0u8; 20];
            want[..given.len()].copy_from_slice(given.as_bytes());
            assert_eq!(serial, want);
            serials.push(serial);
        }
        assert_ne!(serials[0], serials[1]);
    }

    #[test]
    fn get_id_cuts_a_serial_at_twenty_bytes() {
        let block = Block::new("disk", Box::new(MemDisk::new(64 * 1024)));
        let mut f = Fixture::with_block(block.with_serial("abcdefghijklmnopqrstuvwxyz"));
        assert_eq!(&get_id(&mut f), b"abcdefghijklmnopqrst");
    }

    #[test]
    fn get_id_returns_the_device_serial() {
        let block = Block::new("disk", Box::new(MemDisk::new(64 * 1024)));
        let mut f = Fixture::with_block(block.with_serial("vmlab-serial"));
        f.put_header(T_GET_ID, 0);
        // Header -> 20 writable serial bytes -> status.
        f.write_desc(0, desc(f.headers, 16, NEXT, 1));
        f.write_desc(1, desc(f.buf, 20, NEXT | WRITE, 2));
        f.write_desc(2, desc(f.buf + 0x800, 1, WRITE, 0));
        f.submit(0);
        assert_eq!(f.status(), S_OK);
        let mut serial = [0u8; 20];
        f.mem.read_slice(&mut serial, GuestAddress(f.buf)).unwrap();
        assert_eq!(&serial, b"vmlab-serial\0\0\0\0\0\0\0\0");
        assert_eq!(f.used_slot(0), (1, 0, 21));
    }

    #[test]
    fn discard_is_forwarded_per_range() {
        let disk = MemDisk::new(64 * 1024);
        let log = disk.discard_log();
        let mut f = Fixture::new(Box::new(disk));
        // `max_discard_seg` is one range a request, so two ranges are two
        // requests: header -> one 16-byte range (readable) -> status.
        for (sector, sectors) in [(8, 2), (16, 1)] {
            f.put_header(T_DISCARD, 0);
            f.mem
                .write_obj(
                    DiscardRange {
                        sector: Le64::from(sector),
                        num_sectors: Le32::from(sectors),
                        flags: Le32::from(0),
                    },
                    GuestAddress(f.buf),
                )
                .unwrap();
            f.mem
                .write_obj(0xffu8, GuestAddress(f.buf + 0x800))
                .unwrap();
            f.chain_hdr_data_status(16, false);
            f.submit(0);
            assert_eq!(f.status(), S_OK);
        }
        assert_eq!(*log.lock(), vec![(8 * 512, 1024), (16 * 512, 512)]);
    }

    /// One range more than `max_discard_seg` is refused whole: the first
    /// range is not served either.
    #[test]
    fn discard_refuses_more_ranges_than_advertised() {
        let disk = MemDisk::new(64 * 1024);
        let log = disk.discard_log();
        let mut f = Fixture::new(Box::new(disk));
        f.put_header(T_DISCARD, 0);
        for (i, sector) in [8u64, 16].into_iter().enumerate() {
            f.mem
                .write_obj(
                    DiscardRange {
                        sector: Le64::from(sector),
                        num_sectors: Le32::from(1),
                        flags: Le32::from(0),
                    },
                    GuestAddress(f.buf + i as u64 * 16),
                )
                .unwrap();
        }
        f.chain_hdr_data_status(32, false);
        f.submit(0);
        assert_eq!(f.status(), S_UNSUPP);
        assert!(log.lock().is_empty());
    }

    /// virtio-devices-2 F2: the configuration says a discard holds one
    /// range, and the guest picks the readable length of a chain —
    /// descriptors may alias one buffer. What the device serves is bounded
    /// by what it advertised, not by that length.
    #[test]
    fn discard_serves_at_most_the_advertised_segments() {
        let disk = MemDisk::new(1 << 20);
        let log = disk.discard_log();
        let mut f = Fixture::new(Box::new(disk));
        f.put_header(T_DISCARD, 0);
        // One 4 KiB buffer of 256 ranges, each (sector 0, 1 sector).
        let ranges = 0x8000u64;
        for i in 0..256u64 {
            f.mem
                .write_obj(
                    DiscardRange {
                        sector: Le64::from(0),
                        num_sectors: Le32::from(1),
                        flags: Le32::from(0),
                    },
                    GuestAddress(ranges + i * 16),
                )
                .unwrap();
        }
        // Header -> 8 readable descriptors over that one buffer -> status.
        f.write_desc(0, desc(f.headers, 16, NEXT, 1));
        for i in 1..=8u16 {
            f.write_desc(i, desc(ranges, 4096, NEXT, i + 1));
        }
        f.write_desc(9, desc(f.buf + 0x800, 1, WRITE, 0));
        f.mem
            .write_obj(0xffu8, GuestAddress(f.buf + 0x800))
            .unwrap();
        f.submit(0);
        let status = f.status();
        let served = log.lock().len();
        assert!(
            status == S_IOERR || status == S_UNSUPP || served <= MAX_DISCARD_SEG as usize,
            "status {status}, {served} ranges served"
        );
        assert_ne!(status, 0xff, "the request is answered");
    }

    #[test]
    fn read_only_image_fails_writes_and_discards() {
        let mut f = Fixture::new(Box::new(MemDisk::new_read_only(64 * 1024)));
        f.put_header(T_OUT, 1);
        f.chain_hdr_data_status(512, false);
        f.submit(0);
        assert_eq!(f.status(), S_IOERR);

        f.put_header(T_DISCARD, 0);
        f.chain_hdr_data_status(16, false);
        f.submit(0);
        // DISCARD is not advertised for a read-only device: UNSUPP.
        assert_eq!(f.status(), S_UNSUPP);

        // Reads still work.
        f.put_header(T_IN, 1);
        f.chain_hdr_data_status(512, true);
        f.submit(0);
        assert_eq!(f.status(), S_OK);
    }

    #[test]
    fn read_only_advertises_ro_feature() {
        let ro = Block::new("b", Box::new(MemDisk::new_read_only(512)));
        assert_ne!(ro.features() & F_RO, 0);
        assert_eq!(ro.features() & F_DISCARD, 0);
        let rw = Block::new("b", Box::new(MemDisk::new(512)));
        assert_eq!(rw.features() & F_RO, 0);
    }

    #[test]
    fn config_carries_capacity_and_limits() {
        let blk = Block::new("b", Box::new(MemDisk::new(1 << 20)));
        let mut cfg = [0u8; 8];
        blk.read_config(0, &mut cfg);
        assert_eq!(u64::from_le_bytes(cfg), (1 << 20) / 512);
        let mut four = [0u8; 4];
        blk.read_config(OFF_DISCARD as u64, &mut four);
        assert_eq!(u32::from_le_bytes(four), u32::MAX);
        // Reads past the end are zero-padded.
        let mut tail = [0u8; 4];
        blk.read_config(CONFIG_LEN as u64 - 2, &mut tail);
        assert_eq!(tail[2..], [0, 0]);
    }

    #[test]
    fn out_of_range_requests_fail_with_ioerr() {
        let mut f = Fixture::new(Box::new(MemDisk::new(64 * 1024)));
        // The image is 128 sectors; the last full read is at sector 127.
        f.put_header(T_IN, 127);
        f.chain_hdr_data_status(512, true);
        f.submit(0);
        assert_eq!(f.status(), S_OK);
        f.put_header(T_IN, 128);
        f.chain_hdr_data_status(512, true);
        f.submit(0);
        assert_eq!(f.status(), S_IOERR);
    }

    /// Review virtio-devices F5: the guest picks the length of a chain, and
    /// descriptors may alias one region, so a request is checked against the
    /// disk before any of it is copied.
    #[test]
    fn write_larger_than_the_disk_is_refused_before_it_is_buffered() {
        let mut f = Fixture::new(Box::new(MemDisk::new(4096)));
        f.put_header(T_OUT, 0);
        f.write_desc(0, desc(f.headers, 16, NEXT, 1));
        for i in 1..=8 {
            f.write_desc(i, desc(0x10000, 64 * 1024, NEXT, i + 1));
        }
        f.write_desc(9, desc(f.buf + 0x800, 1, WRITE, 0));
        f.submit(0);
        assert_eq!(f.status(), S_IOERR);
        assert!(
            f.block.io_buffer.capacity() <= 4096,
            "{} bytes were buffered for a refused write",
            f.block.io_buffer.capacity()
        );
    }

    /// Review virtio-devices F5: a request the disk does hold is moved in
    /// pieces, so the staging buffer stays bounded whatever the chain's
    /// length. Both directions take the scatter-gather path here: the read's
    /// header is split over two descriptors.
    #[test]
    fn large_requests_are_staged_in_bounded_pieces() {
        const PIECE: u32 = 512 * 1024;
        const PIECES: u16 = 5;
        let len = (PIECE * u32::from(PIECES)) as usize;
        for kind in [T_OUT, T_IN] {
            let disk = MemDisk::new(4 << 20);
            let content = disk.content();
            let mut f = Fixture::new(Box::new(disk));
            let pattern: Vec<u8> = (0..PIECE).map(|i| (i % 241) as u8).collect();
            f.put_header(kind, 8);
            let first_data = if kind == T_OUT {
                f.mem.write_slice(&pattern, GuestAddress(0x40000)).unwrap();
                f.write_desc(0, desc(f.headers, 16, NEXT, 1));
                1
            } else {
                for piece in content.lock()[4096..4096 + len].chunks_mut(PIECE as usize) {
                    piece.copy_from_slice(&pattern);
                }
                f.write_desc(0, desc(f.headers, 8, NEXT, 1));
                f.write_desc(1, desc(f.headers + 8, 8, NEXT, 2));
                2
            };
            let flags = NEXT | if kind == T_IN { WRITE } else { 0 };
            // Every data descriptor names the same 512 KiB of guest memory.
            for i in first_data..first_data + PIECES {
                f.write_desc(i, desc(0x40000, PIECE, flags, i + 1));
            }
            f.write_desc(first_data + PIECES, desc(f.buf + 0x800, 1, WRITE, 0));
            f.submit(0);
            assert_eq!(f.status(), S_OK);
            assert!(
                f.block.io_buffer.capacity() <= IO_CHUNK,
                "{} bytes were staged for one request",
                f.block.io_buffer.capacity()
            );
            if kind == T_OUT {
                let content = content.lock();
                for piece in content[4096..4096 + len].chunks(PIECE as usize) {
                    assert!(piece == pattern.as_slice());
                }
                // The image outside the request keeps its own pattern.
                let untouched = |(i, &b): (usize, &u8)| b == (i % 251) as u8;
                assert!(content[..4096].iter().enumerate().all(untouched));
                assert!(content.iter().enumerate().skip(4096 + len).all(untouched));
            } else {
                // The last piece of the image range is what the aliased
                // region holds at the end.
                let mut received = vec![0; PIECE as usize];
                f.mem
                    .read_slice(&mut received, GuestAddress(0x40000))
                    .unwrap();
                assert!(received == pattern);
                assert_eq!(f.used_slot(0), (1, 0, len as u32 + 1));
            }
        }
    }

    #[test]
    fn unknown_request_type_is_unsupported() {
        let mut f = Fixture::new(Box::new(MemDisk::new(64 * 1024)));
        f.put_header(0xDEAD, 0);
        f.chain_hdr_data_status(512, true);
        f.submit(0);
        assert_eq!(f.status(), S_UNSUPP);
    }

    #[test]
    fn reset_clears_activation() {
        let mut f = Fixture::new(Box::new(MemDisk::new(64 * 1024)));
        f.put_header(T_IN, 0);
        f.chain_hdr_data_status(512, true);
        f.block.reset();
        f.submit(0);
        // Nothing published: the used ring never advanced.
        assert_eq!(f.used_slot(0).0, 0);
        assert!(f.interrupt.notifies.lock().is_empty());
    }

    #[test]
    fn snapshot_restores_ring_positions() {
        let mut f = Fixture::new(Box::new(MemDisk::new(64 * 1024)));
        f.put_header(T_IN, 1);
        f.chain_hdr_data_status(512, true);
        f.submit(0);
        assert_eq!(f.used_slot(0).0, 1);
        let state = f.block.save_state().unwrap();

        // A fresh device with a fresh queue continues from the restored
        // position instead of restarting at slot 0.
        let mut f2 = Fixture::new(Box::new(MemDisk::new(64 * 1024)));
        f2.block.restore_state(&state).unwrap();
        f2.put_header(T_IN, 2);
        f2.chain_hdr_data_status(512, true);
        f2.submit_at(0, 1, 2); // second chain, avail idx 2
        // Used idx goes 1 -> 2 and lands in slot 1 with head 0, not slot 0.
        assert_eq!(f2.used_slot(1), (2, 0, 513));
        assert_eq!(f2.status(), S_OK);
    }

    #[test]
    fn damaged_second_queue_leaves_block_state_intact() {
        let mut block = Block::new("b", Box::new(MemDisk::new(512)))
            .with_num_queues(2)
            .unwrap();
        let f = Fixture::new(Box::new(MemDisk::new(512)));
        let queues = (0..2)
            .map(|_| Queue::new(QUEUE_MAX_SIZE).unwrap())
            .collect();
        block.activate(f.mem, f.interrupt, queues).unwrap();
        let saved = block.save_state().unwrap();
        let mut damaged = saved.clone();
        damaged[17] = 1; // first next_avail
        let size = 15 + QUEUE_STATE_BYTES + 7;
        damaged[size..size + 2].fill(0);
        assert!(block.restore_state(&damaged).is_err());
        assert_eq!(block.save_state().unwrap(), saved);
        block.reset();
        assert!(block.restore_state(&damaged).is_err());
    }

    #[test]
    fn snapshot_rejects_garbage() {
        let mut blk = Block::new("b", Box::new(MemDisk::new(512)));
        assert!(blk.restore_state(&[0u8; 20]).is_err());
        let ok = blk.save_state().unwrap();
        let mut truncated = ok.clone();
        truncated.pop();
        assert!(blk.restore_state(&truncated).is_err());
    }

    #[test]
    fn block_is_send() {
        fn assert_send<T: Send>() {}
        assert_send::<Block>();
    }

    /// A disk whose flush hands out a sync that waits for the test to let
    /// it return (card #1625), with the result it gives, and that says
    /// when its steps ran: the flush ended once `flush_continue` ran.
    struct HeldSyncDisk {
        inner: MemDisk,
        release: Arc<Mutex<std::sync::mpsc::Receiver<std::io::Result<()>>>>,
        log: Arc<Mutex<Vec<&'static str>>>,
        /// Syncs handed out after a flush's first, until none are left, as
        /// qcow2's mappings take one.
        more_syncs: u32,
        /// So many whole flushes fail.
        fails: Arc<Mutex<u32>>,
    }

    impl HeldSyncDisk {
        fn held_sync(&self) -> vmlab_disk::FlushStep {
            let release = self.release.clone();
            vmlab_disk::FlushStep::Sync(vmlab_disk::SyncJob::new(move || {
                release.lock().recv().expect("the test releases the sync")
            }))
        }
    }

    impl vmlab_disk::DiskImage for HeldSyncDisk {
        fn size(&self) -> u64 {
            self.inner.size()
        }
        fn read_only(&self) -> bool {
            false
        }
        fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> vmlab_disk::Result<()> {
            self.log.lock().push("read");
            self.inner.read_at(offset, buf)
        }
        fn write_at(&mut self, offset: u64, buf: &[u8]) -> vmlab_disk::Result<()> {
            self.log.lock().push("write");
            self.inner.write_at(offset, buf)
        }
        fn flush(&mut self) -> vmlab_disk::Result<()> {
            self.log.lock().push("flush");
            let mut fails = self.fails.lock();
            if *fails > 0 {
                *fails -= 1;
                return Err(std::io::Error::other("the host's storage failed").into());
            }
            Ok(())
        }
        fn flush_start(&mut self) -> vmlab_disk::Result<vmlab_disk::FlushStep> {
            self.log.lock().push("flush start");
            Ok(self.held_sync())
        }
        fn flush_continue(&mut self) -> vmlab_disk::Result<vmlab_disk::FlushStep> {
            if self.more_syncs > 0 {
                self.more_syncs -= 1;
                self.log.lock().push("flush step");
                return Ok(self.held_sync());
            }
            self.log.lock().push("flush end");
            Ok(vmlab_disk::FlushStep::Done)
        }
        fn discard(&mut self, offset: u64, len: u64) -> vmlab_disk::Result<()> {
            self.inner.discard(offset, len)
        }
        fn snapshots(&self) -> vmlab_disk::Result<Vec<vmlab_disk::SnapshotInfo>> {
            self.inner.snapshots()
        }
        fn snapshot_create(&mut self, name: &str, size: u64, clock: u64) -> vmlab_disk::Result<()> {
            self.inner.snapshot_create(name, size, clock)
        }
        fn snapshot_apply(&mut self, name: &str) -> vmlab_disk::Result<vmlab_disk::SnapshotInfo> {
            self.inner.snapshot_apply(name)
        }
        fn snapshot_delete(&mut self, name: &str) -> vmlab_disk::Result<()> {
            self.inner.snapshot_delete(name)
        }
        fn write_vmstate(&mut self, offset: u64, buf: &[u8]) -> vmlab_disk::Result<()> {
            self.inner.write_vmstate(offset, buf)
        }
        fn read_vmstate(&mut self, offset: u64, buf: &mut [u8]) -> vmlab_disk::Result<()> {
            self.inner.read_vmstate(offset, buf)
        }
        fn read_snapshot_vmstate(
            &mut self,
            name: &str,
            offset: u64,
            buf: &mut [u8],
        ) -> vmlab_disk::Result<()> {
            self.inner.read_snapshot_vmstate(name, offset, buf)
        }
    }

    /// Four requests in one ring, each with its own header, data and status
    /// byte: a flush, a read of sector 0, a write of sector 1 and a read of
    /// sector 1, at heads 0, 2, 5 and 8, in that order.
    struct HeldFlush {
        f: Fixture,
        content: Arc<Mutex<Vec<u8>>>,
        release: std::sync::mpsc::Sender<std::io::Result<()>>,
        log: Arc<Mutex<Vec<&'static str>>>,
        wakes: std::sync::mpsc::Receiver<u16>,
        fails: Arc<Mutex<u32>>,
    }

    impl HeldFlush {
        const FLUSH_HEAD: u16 = 0;
        const READ_HEAD: u16 = 2;
        const WRITE_HEAD: u16 = 5;
        const READ_AFTER_HEAD: u16 = 8;

        /// `wake`: whether the device gets the kick of a worker.
        fn new(wake: bool) -> Self {
            Self::with_syncs(wake, 0)
        }

        /// `more_syncs`: the syncs the disk hands out after a flush's first.
        fn with_syncs(wake: bool, more_syncs: u32) -> Self {
            let inner = MemDisk::new(64 * 1024);
            let content = inner.content();
            let (release, held) = std::sync::mpsc::channel();
            let log = Arc::new(Mutex::new(Vec::new()));
            let fails = Arc::new(Mutex::new(0));
            let disk = HeldSyncDisk {
                inner,
                release: Arc::new(Mutex::new(held)),
                log: log.clone(),
                more_syncs,
                fails: fails.clone(),
            };
            let mut block = Block::new("virtio-blk@test", Box::new(disk));
            let (kick, wakes) = std::sync::mpsc::channel();
            if wake {
                block.set_queue_wake(Arc::new(move |queue| {
                    let _ = kick.send(queue);
                }));
            }
            let f = Fixture::with_block(block);
            let header = |at: u64, kind: u32, sector: u64| {
                f.mem
                    .write_obj(
                        ReqHeader {
                            kind: Le32::from(kind),
                            reserved: Le32::from(0),
                            sector: Le64::from(sector),
                        },
                        GuestAddress(at),
                    )
                    .unwrap();
            };
            header(0x5000, T_FLUSH, 0);
            f.write_desc(0, desc(0x5000, 16, NEXT, 1));
            f.write_desc(1, desc(0x6000, 1, WRITE, 0));
            header(0x5010, T_IN, 0);
            f.write_desc(2, desc(0x5010, 16, NEXT, 3));
            f.write_desc(3, desc(0x7000, 512, NEXT | WRITE, 4));
            f.write_desc(4, desc(0x6001, 1, WRITE, 0));
            header(0x5020, T_OUT, 1);
            f.mem
                .write_slice(&[0xab; 512], GuestAddress(0x7200))
                .unwrap();
            f.write_desc(5, desc(0x5020, 16, NEXT, 6));
            f.write_desc(6, desc(0x7200, 512, NEXT, 7));
            f.write_desc(7, desc(0x6002, 1, WRITE, 0));
            header(0x5030, T_IN, 1);
            f.write_desc(8, desc(0x5030, 16, NEXT, 9));
            f.write_desc(9, desc(0x7400, 512, NEXT | WRITE, 10));
            f.write_desc(10, desc(0x6003, 1, WRITE, 0));
            // Two more flushes, at heads 11 and 13.
            header(0x5040, T_FLUSH, 0);
            f.write_desc(11, desc(0x5040, 16, NEXT, 12));
            f.write_desc(12, desc(0x6004, 1, WRITE, 0));
            f.write_desc(13, desc(0x5040, 16, NEXT, 14));
            f.write_desc(14, desc(0x6005, 1, WRITE, 0));
            for status in 0..6 {
                f.mem
                    .write_obj(0xffu8, GuestAddress(0x6000 + status))
                    .unwrap();
            }
            Self {
                f,
                content,
                release,
                log,
                wakes,
                fails,
            }
        }

        /// Offer one more request at `slot` of the ring, and kick.
        fn offer(&mut self, slot: u16, head: u16) {
            self.f
                .mem
                .write_obj(
                    Le16::from(head),
                    GuestAddress(self.f.avail + 4 + u64::from(slot) * 2),
                )
                .unwrap();
            self.f
                .mem
                .write_obj(Le16::from(slot + 1), GuestAddress(self.f.avail + 2))
                .unwrap();
            self.f.block.queue_notify(0);
        }

        /// Offer the four requests and kick the queue once.
        fn submit_all(&mut self) {
            self.submit(&[
                Self::FLUSH_HEAD,
                Self::READ_HEAD,
                Self::WRITE_HEAD,
                Self::READ_AFTER_HEAD,
            ]);
        }

        /// Offer the requests at `heads` and kick the queue once.
        fn submit(&mut self, heads: &[u16]) {
            for (slot, head) in heads.iter().copied().enumerate() {
                self.f
                    .mem
                    .write_obj(
                        Le16::from(head),
                        GuestAddress(self.f.avail + 4 + slot as u64 * 2),
                    )
                    .unwrap();
            }
            self.f
                .mem
                .write_obj(
                    Le16::from(heads.len() as u16),
                    GuestAddress(self.f.avail + 2),
                )
                .unwrap();
            self.f.block.queue_notify(0);
        }

        /// The heads on the used ring, in order.
        fn used(&self) -> Vec<u16> {
            let idx = self.f.used_slot(0).0;
            (0..u64::from(idx))
                .map(|slot| self.f.used_slot(slot).1)
                .collect()
        }

        fn status(&self, request: u64) -> u8 {
            self.f.mem.read_obj(GuestAddress(0x6000 + request)).unwrap()
        }
    }

    /// Under the worker a flush's sync runs on a thread of its own (card
    /// #1625): the reads behind it are served while the sync waits, the
    /// write behind it waits for the flush's end and reaches the disk only
    /// then, and the end comes on the worker's kick, with the flush
    /// completed before the write and an interrupt for them.
    #[test]
    fn a_flush_syncs_off_the_queue_and_reads_pass_it_while_writes_wait() {
        let mut h = HeldFlush::new(true);
        h.submit_all();
        assert_eq!(h.used(), [HeldFlush::READ_HEAD, HeldFlush::READ_AFTER_HEAD]);
        assert_eq!((h.status(1), h.status(3)), (S_OK, S_OK));
        assert_eq!((h.status(0), h.status(2)), (0xff, 0xff));
        // The read of sector 1 went ahead of the write, which waits.
        let mut sector1 = vec![0; 512];
        h.f.mem
            .read_slice(&mut sector1, GuestAddress(0x7400))
            .unwrap();
        assert_eq!(sector1, sector_content(1));
        assert_eq!(&h.content.lock()[512..1024], &sector_content(1)[..]);
        assert_eq!(*h.log.lock(), ["flush start", "read", "read"]);
        let interrupts = h.f.interrupt.notifies.lock().len();
        assert_eq!(interrupts, 1);
        // The driver took the two and asks for the interrupt of the next.
        h.f.mem
            .write_obj(Le16::from(2u16), GuestAddress(h.f.avail + 4 + 2 * 16))
            .unwrap();

        h.release.send(Ok(())).unwrap();
        let queue = h.wakes.recv().unwrap();
        assert_eq!(queue, 0);
        h.f.block.queue_notify(queue);
        assert_eq!(
            h.used(),
            [
                HeldFlush::READ_HEAD,
                HeldFlush::READ_AFTER_HEAD,
                HeldFlush::FLUSH_HEAD,
                HeldFlush::WRITE_HEAD
            ]
        );
        assert_eq!((h.status(0), h.status(2)), (S_OK, S_OK));
        assert_eq!(&h.content.lock()[512..1024], &[0xab; 512][..]);
        assert_eq!(
            *h.log.lock(),
            ["flush start", "read", "read", "flush end", "write"]
        );
        assert_eq!(h.f.interrupt.notifies.lock().len(), interrupts + 1);
    }

    /// The flushes that waited behind a flush in flight end with one flush,
    /// after the write that waited between them.
    #[test]
    fn the_flushes_behind_a_flush_in_flight_share_one_flush() {
        let mut h = HeldFlush::new(true);
        h.submit(&[0, 11, HeldFlush::WRITE_HEAD, 13]);
        assert!(h.used().is_empty());
        h.release.send(Ok(())).unwrap();
        h.f.block.queue_notify(h.wakes.recv().unwrap());
        assert_eq!(h.used(), [0, HeldFlush::WRITE_HEAD]);
        assert_eq!(
            *h.log.lock(),
            ["flush start", "flush end", "write", "flush start"]
        );
        h.release.send(Ok(())).unwrap();
        h.f.block.queue_notify(h.wakes.recv().unwrap());
        assert_eq!(h.used(), [0, HeldFlush::WRITE_HEAD, 11, 13]);
        assert_eq!(h.log.lock().len(), 5);
        assert_eq!((h.status(4), h.status(5)), (S_OK, S_OK));
    }

    /// A sync that fails fails its flush, and the requests held behind it
    /// are served all the same.
    #[test]
    fn a_failed_sync_fails_the_flush_and_releases_what_waited() {
        let mut h = HeldFlush::new(true);
        h.submit_all();
        h.release
            .send(Err(std::io::Error::other("the host's storage failed")))
            .unwrap();
        h.f.block.queue_notify(h.wakes.recv().unwrap());
        assert_eq!((h.status(0), h.status(2)), (S_IOERR, S_OK));
        assert_eq!(h.used().len(), 4);
        assert!(!h.log.lock().contains(&"flush end"));
    }

    /// A quiesce ends the flush in flight, waiting for its sync, and serves
    /// what waited behind it: a snapshot holds no request between the ring
    /// and the used ring.
    #[test]
    fn quiesce_ends_a_flush_in_flight_with_the_requests_behind_it() {
        let mut h = HeldFlush::new(true);
        h.submit_all();
        assert_eq!(h.used().len(), 2);
        h.release.send(Ok(())).unwrap();
        h.f.block.quiesce();
        assert_eq!(h.used().len(), 4);
        assert_eq!((h.status(0), h.status(2)), (S_OK, S_OK));
        assert_eq!(&h.content.lock()[512..1024], &[0xab; 512][..]);
        // The kick of the sync's thread finds nothing left to do.
        h.f.block.queue_notify(h.wakes.recv().unwrap());
        assert_eq!(h.used().len(), 4);
    }

    /// A reset drops the flush in flight and what waited behind it; the
    /// kick of its sync's thread finds a device with no queues.
    #[test]
    fn reset_drops_a_flush_in_flight() {
        let mut h = HeldFlush::new(true);
        h.submit_all();
        h.f.block.reset();
        h.release.send(Ok(())).unwrap();
        h.f.block.queue_notify(h.wakes.recv().unwrap());
        assert_eq!(h.used().len(), 2);
        assert!(!h.log.lock().contains(&"write"));
    }

    /// The driver sends a flush and a write together. The write completes
    /// after that flush was sent, so the flush does not cover it: when its
    /// sync fails, the next flush fails too, and the one after works. Before
    /// the fix the next one succeeded, with the write perhaps lost.
    #[test]
    fn a_failed_sync_fails_the_next_flush_for_a_write_beside_the_first() {
        for wake in [true, false] {
            let mut h = HeldFlush::new(wake);
            let gone = || Err(std::io::Error::other("the host's storage failed"));
            if wake {
                h.submit(&[HeldFlush::WRITE_HEAD, 0]);
                h.release.send(gone()).unwrap();
                h.f.block.queue_notify(h.wakes.recv().unwrap());
            } else {
                *h.fails.lock() = 1;
                h.submit(&[HeldFlush::WRITE_HEAD, 0]);
            }
            assert_eq!((h.status(2), h.status(0)), (S_OK, S_IOERR));
            for (request, slot, head, status) in [(4, 2, 11, S_IOERR), (5, 3, 13, S_OK)] {
                h.offer(slot, head);
                if wake {
                    h.release.send(Ok(())).unwrap();
                    h.f.block.queue_notify(h.wakes.recv().unwrap());
                }
                assert_eq!(h.status(request), status);
            }
        }
    }

    /// A reset gives up a flush whose sync then fails: the next flush waits
    /// for that sync and reports it, and the one after works. A write does
    /// not wait for it. Before the fix nobody heard of the failure.
    #[test]
    fn the_flush_after_a_reset_reports_the_sync_that_the_reset_gave_up() {
        let mut h = HeldFlush::new(true);
        h.submit(&[0]);
        h.f.block.reset();
        h.f.reactivate();
        h.submit(&[11, HeldFlush::WRITE_HEAD]);
        assert_eq!((h.status(4), h.status(2)), (0xff, S_OK));
        h.release
            .send(Err(std::io::Error::other("the host's storage failed")))
            .unwrap();
        h.f.block.queue_notify(h.wakes.recv().unwrap());
        assert_eq!(h.status(4), 0xff, "its own sync runs");
        h.release.send(Ok(())).unwrap();
        h.f.block.queue_notify(h.wakes.recv().unwrap());
        assert_eq!(h.status(4), S_IOERR);
        h.offer(2, 13);
        h.release.send(Ok(())).unwrap();
        h.f.block.queue_notify(h.wakes.recv().unwrap());
        assert_eq!(h.status(5), S_OK);
    }

    /// A driver without VIRTIO_BLK_F_FLUSH sends a flush, which waits for the
    /// sync that a reset gave up, and then a write, whose own sync waits for
    /// it too. The flush still gets its answer, on the kick of that sync or
    /// from a quiesce. Before the fix it waited until a later flush.
    #[test]
    fn a_flush_behind_a_sync_that_a_reset_gave_up_is_answered_after_a_synced_write() {
        for (fails, quiesce, status) in [
            (false, false, S_OK),
            (true, false, S_IOERR),
            (false, true, S_OK),
        ] {
            let mut h = HeldFlush::new(true);
            h.submit(&[0]);
            h.f.block.reset();
            h.f.reactivate();
            let features = h.f.block.features() & !F_FLUSH;
            h.f.block.ack_features(features);
            // The sync returns once the write is at the disk, so that the
            // write finds it in flight.
            let (log, release) = (h.log.clone(), h.release.clone());
            let releaser = std::thread::spawn(move || {
                while !log.lock().contains(&"write") {
                    std::thread::yield_now();
                }
                let result = match fails {
                    true => Err(std::io::Error::other("the host's storage failed")),
                    false => Ok(()),
                };
                release.send(result).unwrap();
            });
            h.submit(&[11, HeldFlush::WRITE_HEAD]);
            releaser.join().unwrap();
            assert_eq!(h.used(), [HeldFlush::WRITE_HEAD]);
            assert_eq!(h.status(4), 0xff);
            assert_eq!(*h.log.lock(), ["flush start", "write", "flush"]);

            if quiesce {
                h.release.send(Ok(())).unwrap();
                h.f.block.quiesce();
            } else {
                h.f.block.queue_notify(h.wakes.recv().unwrap());
                assert_eq!(h.log.lock().last(), Some(&"flush start"));
                h.release.send(Ok(())).unwrap();
                h.f.block.queue_notify(h.wakes.recv().unwrap());
            }
            assert_eq!(h.used(), [HeldFlush::WRITE_HEAD, 11]);
            assert_eq!(h.status(4), status);
        }
    }

    /// A driver that does not take VIRTIO_BLK_F_FLUSH sends no flush: a write
    /// completes after a sync, and one whose sync fails fails. With the
    /// feature a write starts no sync.
    #[test]
    fn a_write_is_synced_for_a_driver_without_the_flush_feature() {
        for (flush, fails, status, log) in [
            (true, 0, S_OK, &["write"][..]),
            (false, 0, S_OK, &["write", "flush"][..]),
            (false, 1, S_IOERR, &["write", "flush"][..]),
        ] {
            let mut h = HeldFlush::new(true);
            if !flush {
                let features = h.f.block.features() & !F_FLUSH;
                h.f.block.ack_features(features);
            }
            *h.fails.lock() = fails;
            h.submit(&[HeldFlush::WRITE_HEAD]);
            assert_eq!(h.status(2), status);
            assert_eq!(*h.log.lock(), log);
        }
    }

    /// A flush with two syncs (qcow2's refcounts, then its mappings)
    /// completes only after the second returned: after the first, the
    /// flush is still in flight, its status unwritten, and the write
    /// behind it has not reached the disk (card #1625).
    #[test]
    fn a_flush_completes_only_after_its_last_sync() {
        let mut h = HeldFlush::with_syncs(true, 1);
        h.submit_all();
        h.release.send(Ok(())).unwrap();
        h.f.block.queue_notify(h.wakes.recv().unwrap());
        assert_eq!(h.used(), [HeldFlush::READ_HEAD, HeldFlush::READ_AFTER_HEAD]);
        assert_eq!((h.status(0), h.status(2)), (0xff, 0xff));
        assert_eq!(&h.content.lock()[512..1024], &sector_content(1)[..]);
        assert_eq!(*h.log.lock(), ["flush start", "read", "read", "flush step"]);

        h.release.send(Ok(())).unwrap();
        h.f.block.queue_notify(h.wakes.recv().unwrap());
        assert_eq!(
            h.used(),
            [
                HeldFlush::READ_HEAD,
                HeldFlush::READ_AFTER_HEAD,
                HeldFlush::FLUSH_HEAD,
                HeldFlush::WRITE_HEAD
            ]
        );
        assert_eq!((h.status(0), h.status(2)), (S_OK, S_OK));
        assert_eq!(
            *h.log.lock(),
            [
                "flush start",
                "read",
                "read",
                "flush step",
                "flush end",
                "write"
            ]
        );
    }

    /// A write completed before a flush reaches the disk before the flush
    /// starts, and a read served while the flush is in flight returns it.
    #[test]
    fn a_read_during_a_flush_returns_the_write_completed_before_it() {
        let mut h = HeldFlush::new(true);
        h.submit(&[
            HeldFlush::WRITE_HEAD,
            HeldFlush::FLUSH_HEAD,
            HeldFlush::READ_AFTER_HEAD,
        ]);
        assert_eq!(
            h.used(),
            [HeldFlush::WRITE_HEAD, HeldFlush::READ_AFTER_HEAD]
        );
        assert_eq!((h.status(2), h.status(3), h.status(0)), (S_OK, S_OK, 0xff));
        let mut sector1 = vec![0; 512];
        h.f.mem
            .read_slice(&mut sector1, GuestAddress(0x7400))
            .unwrap();
        assert_eq!(sector1, [0xab; 512]);
        assert_eq!(*h.log.lock(), ["write", "flush start", "read"]);

        h.release.send(Ok(())).unwrap();
        h.f.block.queue_notify(h.wakes.recv().unwrap());
        assert_eq!(
            h.used(),
            [
                HeldFlush::WRITE_HEAD,
                HeldFlush::READ_AFTER_HEAD,
                HeldFlush::FLUSH_HEAD
            ]
        );
        assert_eq!(h.status(0), S_OK);
    }

    /// A quiesce takes a flush with two syncs through both before it
    /// completes it and the write behind it.
    #[test]
    fn quiesce_runs_every_sync_of_a_flush_in_flight() {
        let mut h = HeldFlush::with_syncs(true, 1);
        h.submit_all();
        h.release.send(Ok(())).unwrap();
        h.release.send(Ok(())).unwrap();
        h.f.block.quiesce();
        assert_eq!(h.used().len(), 4);
        assert_eq!((h.status(0), h.status(2)), (S_OK, S_OK));
        assert_eq!(
            *h.log.lock(),
            [
                "flush start",
                "read",
                "read",
                "flush step",
                "flush end",
                "write"
            ]
        );
    }

    /// A restore drops the flush in flight and what waited behind it: the
    /// flush is never reported done, and the held write never runs.
    #[test]
    fn restore_drops_a_flush_in_flight() {
        let mut h = HeldFlush::new(true);
        h.submit_all();
        let saved = h.f.block.save_state().unwrap();
        h.f.block.restore_state(&saved).unwrap();
        h.release.send(Ok(())).unwrap();
        h.f.block.queue_notify(h.wakes.recv().unwrap());
        assert_eq!(h.used(), [HeldFlush::READ_HEAD, HeldFlush::READ_AFTER_HEAD]);
        assert_eq!((h.status(0), h.status(2)), (0xff, 0xff));
        assert!(!h.log.lock().contains(&"flush end"));
        assert!(!h.log.lock().contains(&"write"));
    }

    /// Without a worker's kick a flush runs whole in `queue_notify`, as
    /// before, and everything completes in ring order.
    #[test]
    fn without_a_wake_a_flush_runs_in_line() {
        let mut h = HeldFlush::new(false);
        h.submit_all();
        assert_eq!(
            h.used(),
            [
                HeldFlush::FLUSH_HEAD,
                HeldFlush::READ_HEAD,
                HeldFlush::WRITE_HEAD,
                HeldFlush::READ_AFTER_HEAD
            ]
        );
        assert_eq!(*h.log.lock(), ["flush", "read", "write", "read"]);
    }
}
