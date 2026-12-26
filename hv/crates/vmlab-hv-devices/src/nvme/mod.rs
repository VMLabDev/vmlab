//! An NVM Express controller as a PCI function: the standard part of N12 of
//! the asahi design (card Z10), on a [`DiskImage`].
//!
//! Sources: the NVM Express Base Specification 1.4 (the registers of section
//! 3, the queues of section 4, the admin commands of section 5, the NVM
//! command set of section 6), the PCI Local Bus Specification 3.0 and the
//! PCI Express Base Specification 4.0 for the configuration space and MSI-X.
//! QEMU's `nvme` device on the aarch64 `virt` machine is the oracle as a
//! running program, through qtest (`docs/hwref/virt-nvme-oracle.json`,
//! recorded by `scripts/virt-nvme-oracle.py`): the identity, the
//! configuration space, the register values, the status codes and the
//! identify data are what it presents, except where `tests.rs` names a
//! difference and its reason. No QEMU source was read.
//!
//! One namespace (NSID 1) of 512-byte blocks covers the image (4096-byte
//! blocks behind the ANS2, [`Nvme::with_4k_blocks`], which has two small
//! namespaces more, [`m1_store`]). The
//! controller has 64 I/O queue pairs, 65 MSI-X vectors and INTx. A doorbell
//! write runs the commands it makes visible before it returns, so a saved
//! state never holds a command in flight. The only commands that stay
//! outstanding are asynchronous event requests, and the controller has no
//! event to complete them with, and the flushes and the writes whose host I/O
//! runs on a thread of its own ([`Nvme::set_flush_wake`], the ANS2's linear
//! queues). Its owner waits for them before a snapshot. One whose completion
//! then still waits for room in its queue goes into the owner's state
//! ([`Nvme::ended`]).

pub mod m1_store;
#[cfg(test)]
mod tests;

use std::collections::VecDeque;
use std::sync::{Arc, mpsc};

use parking_lot::{Condvar, Mutex};
use vm_memory::{Bytes, GuestAddress};
use vmlab_disk::DiskImage;

use crate::sync_errors::SyncErrors;
use crate::{
    BarInfo, BarKind, DeviceError, GuestMemory, IrqLine, MsiMessage, MsiSink, PciDevice,
    PciSnapshot, Resettable, Snapshot,
};
use m1_store::M1Store;

/// CAP: MQES 2047, CQR, TO 7.5 s, the NVM and the I/O command sets, MPSMAX
/// 64 KiB.
const CAP: u64 = 0x0040_0820_0f01_07ff;
const VS: u32 = 0x0001_0400;
const BAR_SIZE: u64 = 0x4000;
const VECTORS: usize = 65;
const MSIX_TABLE: u64 = 0x2000;
const MSIX_PBA: u64 = 0x3000;
/// I/O queue pairs, and so the highest I/O queue identifier.
const IO_QUEUES: usize = 64;
const MAX_ENTRIES: u32 = (CAP & 0xffff) as u32 + 1;
/// MDTS where no other is set: 2^7 pages of the minimum page size, 4 KiB.
const MDTS: u8 = 7;
/// NN where no other count is set: namespaces 2 to 256 are inactive.
const NAMESPACES: u32 = 256;
/// The vendor admin opcodes that [`Nvme::with_apple_vendor_commands`]
/// completes.
pub const APPLE_ADMIN: [u8; 2] = [0xc2, 0xd8];
/// The vendor feature that [`Nvme::with_apple_vendor_commands`] accepts in
/// set features.
pub const APPLE_FEATURE: u32 = 0xc3;
/// AERL 3: four outstanding asynchronous event requests.
const AER_LIMIT: u32 = 4;
const SERIAL_BYTES: usize = 20;
/// ONCS: dataset management and write zeroes.
const ONCS: u16 = 0x000c;
/// Composite temperature in kelvin, and its default thresholds.
const TEMPERATURE: u16 = 0x143;
const WCTEMP: u16 = 0x157;
const CCTEMP: u16 = 0x175;

const CAP_MSIX: usize = 0x40;
const CAP_PM: usize = 0x60;
const CAP_PCIE: usize = 0x80;

/// The status field of a completion: Do Not Retry in bit 14, the status
/// code type in bits 8 to 10, the status code in bits 0 to 7.
mod status {
    const DNR: u16 = 1 << 14;
    pub const SUCCESS: u16 = 0;
    pub const INVALID_OPCODE: u16 = DNR | 0x01;
    pub const INVALID_FIELD: u16 = DNR | 0x02;
    pub const DATA_TRANSFER: u16 = 0x04;
    pub const INTERNAL: u16 = 0x06;
    pub const INVALID_NAMESPACE: u16 = DNR | 0x0b;
    pub const INVALID_PRP_OFFSET: u16 = DNR | 0x13;
    pub const WRITE_PROTECTED: u16 = DNR | 0x20;
    pub const LBA_RANGE: u16 = DNR | 0x80;
    pub const INVALID_CQ: u16 = DNR | 0x100;
    pub const INVALID_QID: u16 = DNR | 0x101;
    pub const INVALID_QSIZE: u16 = DNR | 0x102;
    pub const AER_LIMIT: u16 = 0x105;
    pub const INVALID_VECTOR: u16 = DNR | 0x108;
    pub const INVALID_DELETION: u16 = 0x10c;
}

fn le16(bytes: &[u8]) -> u16 {
    u16::from_le_bytes(bytes[..2].try_into().unwrap())
}
fn le32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes[..4].try_into().unwrap())
}
fn le64(bytes: &[u8]) -> u64 {
    u64::from_le_bytes(bytes[..8].try_into().unwrap())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Sq {
    base: u64,
    size: u32,
    head: u32,
    tail: u32,
    cqid: u16,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Cq {
    base: u64,
    size: u32,
    head: u32,
    tail: u32,
    phase: bool,
    interrupts: bool,
    vector: u16,
}

impl Cq {
    fn pending(&self) -> bool {
        self.head != self.tail
    }

    fn full(&self) -> bool {
        (self.tail + 1) % self.size == self.head
    }
}

/// What a command asks for, without an address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape {
    pub nsid: u32,
    /// The count of blocks or ranges of an I/O command as it gives it (NLB
    /// or NR, from zero).
    pub count: u16,
    /// Which PRPs of the TCB are zero.
    pub zero_prps: [bool; 2],
    /// FUA of a write.
    pub fua: bool,
}

/// Who notes the commands of the linear queues for a diagnosis
/// ([`Nvme::set_recorder`]).
pub(crate) trait CommandRecorder: Send + Sync {
    /// The controller takes the command at `tag`. A command that waits for
    /// a flush starts more than once.
    fn start(&self, qid: usize, tag: u32, opcode: u8, cid: u16, shape: Shape);
    /// The completion entry of command `cid` is in guest memory.
    fn complete(&self, qid: usize, cid: u16, status: u16);
    /// A sync of the image begins (card #3047).
    fn syncing(&self);
    /// A sync of the image returned after `took` (card #2996).
    fn synced(&self, took: std::time::Duration);
    /// The level of the interrupt line.
    fn line(&self, high: bool);
    /// The head doorbell of queue `qid` consumed `count` entries.
    fn consume(&self, qid: usize, count: u32);
    /// The controller was disabled: its commands are gone.
    fn reset(&self);
    /// A snapshot was restored: the commands before it are gone.
    fn forget(&self);
}

/// Completion state shared with the ANS2 MMIO front end. Its lock covers
/// publication and acknowledgement, never backing disk I/O.
pub(crate) struct CompletionQueues {
    queues: [Option<Cq>; IO_QUEUES + 1],
    irq: Arc<dyn IrqLine>,
    /// INTMS. It is here and nowhere else, so that a write of it takes
    /// effect while the owner of the controller waits for the disk.
    mask: u32,
    intx_enabled: bool,
    pin_enabled: bool,
    /// Cards #2927 and #3047, on the ANS2.
    recorder: Option<Arc<dyn CommandRecorder>>,
}

impl CompletionQueues {
    fn update_line(&self) -> bool {
        let level = self.intx_enabled
            && self.queues.iter().flatten().any(|cq| {
                cq.interrupts
                    && cq.pending()
                    && (cq.vector >= 32 || self.mask & (1 << cq.vector) == 0)
            });
        self.irq.set_level(level && self.pin_enabled);
        if let Some(recorder) = &self.recorder {
            recorder.line(level && self.pin_enabled);
        }
        level
    }

    pub(crate) fn acknowledge(&mut self, qid: usize, head: u32) -> bool {
        if !self.set_head(qid, head) {
            return false;
        }
        self.update_line();
        true
    }

    /// A write of INTMS (`set`) or INTMC.
    pub(crate) fn set_mask(&mut self, vectors: u32, set: bool) {
        if set {
            self.mask |= vectors;
        } else {
            self.mask &= !vectors;
        }
        self.update_line();
    }

    fn set_head(&mut self, qid: usize, head: u32) -> bool {
        let Some(cq) = self.queues[qid].as_mut() else {
            return false;
        };
        if head >= cq.size {
            return false;
        }
        let consumed = (head + cq.size - cq.head) % cq.size;
        cq.head = head;
        if let Some(recorder) = &self.recorder {
            recorder.consume(qid, consumed);
        }
        true
    }
}

/// The features a Set Features command changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Features {
    arbitration: u32,
    temperature_over: u16,
    temperature_under: u16,
    error_recovery: u32,
    write_cache: bool,
    coalescing: u32,
    write_atomicity: u32,
    async_events: u32,
}

impl Default for Features {
    fn default() -> Self {
        Self {
            arbitration: 7,
            temperature_over: WCTEMP,
            temperature_under: 0,
            error_recovery: 0,
            write_cache: true,
            coalescing: 0,
            write_atomicity: 0,
            async_events: 0,
        }
    }
}

/// What the SMART log counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Counters {
    blocks_read: u64,
    blocks_written: u64,
    reads: u64,
    writes: u64,
}

/// One submission queue entry.
struct Command {
    opcode: u8,
    cid: u16,
    nsid: u32,
    prp1: u64,
    prp2: u64,
    cdw: [u32; 6],
}

impl Command {
    /// Force Unit Access of a write and a write of zeroes: the data is on
    /// stable storage before the command completes.
    fn fua(&self) -> bool {
        self.cdw[2] & 1 << 30 != 0
    }

    fn parse(bytes: &[u8; 64]) -> Self {
        Self {
            opcode: bytes[0],
            cid: le16(&bytes[2..]),
            nsid: le32(&bytes[4..]),
            prp1: le64(&bytes[24..]),
            prp2: le64(&bytes[32..]),
            cdw: std::array::from_fn(|i| le32(&bytes[40 + 4 * i..])),
        }
    }
}

/// How a command ended: the result in DW0, or a status, or nothing yet.
enum Outcome {
    Done(u32, u16),
    /// An asynchronous event request the controller holds.
    Held,
}

fn sync_status(durable: bool) -> u16 {
    if durable {
        status::SUCCESS
    } else {
        status::INTERNAL
    }
}

fn done(status: u16) -> Outcome {
    Outcome::Done(0, status)
}

/// An NVMe controller with one namespace on a disk image.
pub struct Nvme {
    id: String,
    memory: GuestMemory,
    msi: Arc<dyn MsiSink>,
    disk: Box<dyn DiskImage>,
    serial: [u8; SERIAL_BYTES],
    config: [u8; 256],
    cc: u32,
    csts: u32,
    aqa: u32,
    asq: u64,
    acq: u64,
    sqs: [Option<Sq>; IO_QUEUES + 1],
    cqs: Arc<Mutex<CompletionQueues>>,
    /// Address low, address high, data and vector control of each vector.
    table: [[u32; 4]; VECTORS],
    pending: [bool; VECTORS],
    features: Features,
    counters: Counters,
    events: u32,
    /// The PCI vendor and the model number of identify controller.
    identity: (u16, &'static str),
    /// Whether OAES offers the namespace attribute notices.
    event_notices: bool,
    /// NN of identify controller: namespace 1 is the disk, and the ones
    /// after it to this number are inactive, but for `m1_store`.
    namespaces: u32,
    /// Namespaces 2 and 3, where the controller has those of the M1
    /// ([`Nvme::with_m1_store`]).
    m1_store: Option<M1Store>,
    /// The types of the M1's namespaces, by their numbers
    /// ([`m1_store::TYPE`]).
    namespace_types: Vec<(u32, u32)>,
    /// The most entries of an I/O queue: CAP.MQES and 1.
    max_entries: u32,
    /// Whether the vendor commands of Apple's driver complete
    /// ([`Nvme::with_apple_vendor_commands`]).
    apple_vendor: bool,
    /// The LBA format of the namespace: the index in the table of
    /// identify namespace, 0 (512-byte blocks) or 4 (4096-byte blocks).
    lba_format: u8,
    /// MDTS of identify controller: a command moves at most 2^`mdts` pages
    /// of 4 KiB.
    mdts: u8,
    /// Linear submission queues (card Z11, the ANS2 front of `apple/
    /// ans.rs`): the submission doorbells of the ring are ignored, and a
    /// command runs when [`Nvme::linear_submit`] names its slot.
    linear: bool,
    /// What the thread of a flush calls when its sync returned
    /// ([`Nvme::set_flush_wake`]). Without it a flush syncs in place.
    flush_wake: Option<Arc<dyn Fn() + Send + Sync>>,
    /// The flush whose sync runs on a thread of its own.
    flushing: Option<Flushing>,
    /// Which flush reports a sync that failed ([`Nvme::sync_lost`]).
    sync_errors: SyncErrors,
    /// The syncs that failed.
    failed_syncs: u64,
    /// The commands that wait for a sync that did not start yet.
    to_sync: Vec<Waiter>,
    /// The thread that writes, on an image that has a writer.
    writes: Option<Writes>,
    /// What ended and waits for its completion, in order.
    ended: VecDeque<Ended>,
}

/// A command that completes when a sync of the image ends.
#[derive(Clone, Copy, Debug)]
struct Waiter {
    sqid: usize,
    cid: u16,
    /// Every completed write must be durable: a flush, or the write cache
    /// goes off. Else it is a write whose own data must be.
    flush: bool,
    /// [`Nvme::failed_syncs`] when it started. A sync that fails between the
    /// write and the write's own sync can have lost its data.
    failed_syncs: u64,
}

/// A sync of the image that runs on a thread of its own (card #2865).
struct Flushing {
    /// The commands that complete when it ends, each with its queue: a flush,
    /// and those that waited for the one before and share this one's sync
    /// (card #2996). Without any the guest gave the sync up. Its result still
    /// counts: the host reports an error of its storage once.
    waiters: Vec<Waiter>,
    result: Arc<Mutex<Option<std::io::Result<()>>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// A flush or a write that ended on a thread of its own and whose completion
/// waits for room in its queue, as a snapshot keeps it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Ended {
    pub sqid: u8,
    pub cid: u16,
    pub status: u16,
}

/// The bytes that the writes in flight may hold. A write beyond waits, so
/// that a guest that reuses its tags early cannot fill the host's memory.
const WRITES_IN_FLIGHT: usize = 64 << 20;

/// The thread that writes to the image for the linear queues (card #2996),
/// one write at a time and in order. The host can hold a write for seconds,
/// and the commands behind it go on.
struct Writes {
    jobs: Option<mpsc::Sender<WriteJob>>,
    state: Arc<(Mutex<Written>, Condvar)>,
    thread: Option<std::thread::JoinHandle<()>>,
}

struct WriteJob {
    waiter: Waiter,
    /// The data must be durable before the command completes (FUA).
    fua: bool,
    offset: u64,
    data: WriteData,
    /// What the SMART log counts for it.
    blocks: Option<u64>,
}

enum WriteData {
    Bytes(Vec<u8>),
    /// So many zeroes, which no buffer holds: one write of zeroes covers up
    /// to 256 MiB.
    Zeroes(u64),
}

/// What a write of zeroes gives the host at a time.
static ZEROES: [u8; 1 << 16] = [0; 1 << 16];

impl WriteData {
    /// The host memory that it holds.
    fn held(&self) -> usize {
        match self {
            Self::Bytes(bytes) => bytes.len(),
            Self::Zeroes(_) => 0,
        }
    }

    fn write(&self, writer: &mut vmlab_disk::ImageWriter, offset: u64) -> std::io::Result<()> {
        match self {
            Self::Bytes(bytes) => writer.write_at(offset, bytes),
            Self::Zeroes(len) => {
                let mut done = 0;
                while done < *len {
                    let piece = (len - done).min(ZEROES.len() as u64);
                    writer.write_at(offset + done, &ZEROES[..piece as usize])?;
                    done += piece;
                }
                Ok(())
            }
        }
    }
}

#[derive(Default)]
struct Written {
    /// The writes that did not return, and their bytes.
    count: usize,
    bytes: usize,
    /// Those that did, without their data, and whether each worked.
    done: Vec<(WriteJob, bool)>,
}

impl Writes {
    fn new(
        mut writer: vmlab_disk::ImageWriter,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> std::io::Result<Self> {
        let (jobs, work) = mpsc::channel::<WriteJob>();
        let state = Arc::new((Mutex::new(Written::default()), Condvar::new()));
        let shared = state.clone();
        let thread = std::thread::Builder::new()
            .name("nvme-write".into())
            .spawn(move || {
                for mut job in work {
                    let written = job.data.write(&mut writer, job.offset).is_ok();
                    let (state, returned) = &*shared;
                    let mut state = state.lock();
                    state.count -= 1;
                    state.bytes -= job.data.held();
                    job.data = WriteData::Zeroes(0);
                    state.done.push((job, written));
                    drop(state);
                    returned.notify_all();
                    wake();
                }
            })?;
        Ok(Self {
            jobs: Some(jobs),
            state,
            thread: Some(thread),
        })
    }

    fn start(&self, job: WriteJob) {
        let (state, returned) = &*self.state;
        let mut state = state.lock();
        while state.count != 0 && state.bytes + job.data.held() > WRITES_IN_FLIGHT {
            returned.wait(&mut state);
        }
        state.count += 1;
        state.bytes += job.data.held();
        drop(state);
        self.jobs
            .as_ref()
            .expect("the jobs end with the thread")
            .send(job)
            .expect("the NVMe write thread is alive");
    }

    fn in_flight(&self) -> bool {
        self.state.0.lock().count != 0
    }

    fn wait(&self) {
        let (state, returned) = &*self.state;
        let mut state = state.lock();
        while state.count != 0 {
            returned.wait(&mut state);
        }
    }
}

impl Drop for Writes {
    fn drop(&mut self) {
        self.jobs = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// What [`Nvme::linear_submit`] did with a slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Linear {
    /// The command ran, and its completion is posted (or held, for an
    /// asynchronous event request).
    Done,
    /// The completion queue is full: nothing was read. Submit it again
    /// when the host consumes an entry.
    Full,
    /// No enabled controller, no such queue or no such slot.
    Ignored,
    /// A flush is in flight and the command is another flush, or a write
    /// that the image does not take meanwhile: it waits for the flush to
    /// end, and nothing was run. Submit it again then.
    Wait,
}

/// What [`Nvme::advance_flush`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Advance {
    /// No flush is in flight, or its sync still runs.
    Pending,
    /// The flush ended. Its completion is posted, or waits for room in its
    /// completion queue (card #2927): a call after the host consumed an
    /// entry posts it.
    Done,
}

/// The NVMMU's copy of a command (card Z11): the PRPs that the command may
/// use, from its TCB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Tcb {
    pub prp1: u64,
    pub prp2: u64,
}

fn power_on_config() -> [u8; 256] {
    let mut c = [0; 256];
    c[..4].copy_from_slice(&0x0010_1b36u32.to_le_bytes());
    c[6] = 0x10;
    c[8..12].copy_from_slice(&0x0108_0202u32.to_le_bytes());
    c[0x2c..0x30].copy_from_slice(&0x1100_1af4u32.to_le_bytes());
    c[0x34] = CAP_MSIX as u8;
    c[0x3d] = 1;
    // MSI-X: 65 vectors, the table and the PBA in BAR0.
    c[CAP_MSIX..CAP_MSIX + 4].copy_from_slice(&[0x11, CAP_PCIE as u8, VECTORS as u8 - 1, 0]);
    c[CAP_MSIX + 4..CAP_MSIX + 8].copy_from_slice(&(MSIX_TABLE as u32).to_le_bytes());
    c[CAP_MSIX + 8..CAP_MSIX + 12].copy_from_slice(&(MSIX_PBA as u32).to_le_bytes());
    // Power management, version 3, with No_Soft_Reset.
    c[CAP_PM..CAP_PM + 4].copy_from_slice(&[0x01, 0, 0x03, 0]);
    c[CAP_PM + 4] = 0x08;
    // PCI Express, version 2, a root complex integrated endpoint.
    c[CAP_PCIE..CAP_PCIE + 4].copy_from_slice(&[0x10, CAP_PM as u8, 0x92, 0]);
    c[CAP_PCIE + 4..CAP_PCIE + 8].copy_from_slice(&0x1000_8020u32.to_le_bytes());
    c[CAP_PCIE + 0x0c..CAP_PCIE + 0x10].copy_from_slice(&0x0000_0411u32.to_le_bytes());
    c[CAP_PCIE + 0x12] = 0x11;
    c[CAP_PCIE + 0x24..CAP_PCIE + 0x28].copy_from_slice(&0x0030_0000u32.to_le_bytes());
    c
}

fn ascii(field: &mut [u8], text: &[u8]) {
    field.fill(b' ');
    field[..text.len()].copy_from_slice(text);
}

impl Nvme {
    /// A controller whose namespace is `disk`. `serial` is the serial
    /// number it reports (at most 20 bytes, printable ASCII), `irq` INTA
    /// as the machine routes it, and `msi` where MSI-X messages go.
    pub fn new(
        id: impl Into<String>,
        memory: GuestMemory,
        irq: Arc<dyn IrqLine>,
        msi: Arc<dyn MsiSink>,
        disk: Box<dyn DiskImage>,
        serial: &str,
    ) -> Result<Self, DeviceError> {
        let bytes = serial.as_bytes();
        if bytes.is_empty()
            || bytes.len() > SERIAL_BYTES
            || !bytes.iter().all(|b| (0x20..0x7f).contains(b))
        {
            return Err(DeviceError::State(format!(
                "NVMe serial `{serial}`: 1 to 20 printable ASCII bytes"
            )));
        }
        if disk.size() < 512 {
            return Err(DeviceError::State("an NVMe namespace needs a block".into()));
        }
        let mut field = [b' '; SERIAL_BYTES];
        field[..bytes.len()].copy_from_slice(bytes);
        let mut nvme = Self {
            id: id.into(),
            memory,
            msi,
            disk,
            serial: field,
            config: power_on_config(),
            cc: 0,
            csts: 0,
            aqa: 0,
            asq: 0,
            acq: 0,
            sqs: [None; IO_QUEUES + 1],
            cqs: Arc::new(Mutex::new(CompletionQueues {
                queues: [None; IO_QUEUES + 1],
                irq,
                mask: 0,
                intx_enabled: true,
                pin_enabled: true,
                recorder: None,
            })),
            table: [[0, 0, 0, 1]; VECTORS],
            pending: [false; VECTORS],
            features: Features::default(),
            counters: Counters::default(),
            events: 0,
            identity: (0x1b36, "QEMU NVMe Ctrl"),
            event_notices: true,
            namespaces: NAMESPACES,
            m1_store: None,
            namespace_types: Vec::new(),
            max_entries: MAX_ENTRIES,
            apple_vendor: false,
            lba_format: 0,
            mdts: MDTS,
            linear: false,
            flush_wake: None,
            flushing: None,
            sync_errors: SyncErrors::default(),
            failed_syncs: 0,
            to_sync: Vec::new(),
            writes: None,
            ended: VecDeque::new(),
        };
        nvme.power_on();
        Ok(nvme)
    }

    /// The same controller with the PCI vendor `vid` (also the subsystem
    /// vendor) and the model number `model` in identify controller, in place
    /// of QEMU's (card Z11).
    pub fn with_identity(mut self, vid: u16, model: &'static str) -> Self {
        self.identity = (vid, model);
        self
    }

    /// The same controller with no asynchronous event notices in OAES of
    /// identify controller (card Z11: the ANS2's driver submits no
    /// asynchronous event request, and Linux's core would ask it to for a
    /// notice OAES offers).
    pub fn without_event_notices(mut self) -> Self {
        self.event_notices = false;
        self
    }

    /// The same controller with `count` namespaces in NN of identify
    /// controller, of which namespace 1 is the disk and the others are
    /// inactive (card #2782, stop S5: Apple's driver of the ANS2 takes the
    /// 256 of QEMU's controller as no namespace at all, and identifies
    /// each namespace up to a count that it accepts).
    pub fn with_namespace_count(mut self, count: u32) -> Self {
        self.namespaces = count.max(1);
        self
    }

    /// The same controller with the two small namespaces of the M1 as 2
    /// and 3 (card #3104, [`m1_store`]).
    pub fn with_m1_store(mut self) -> Self {
        self.namespaces = self.namespaces.max(m1_store::EAN);
        self.m1_store = Some(M1Store::default());
        self
    }

    /// Tell the guest the types of the M1's namespaces, each a number of a
    /// namespace and its type ([`m1_store::TYPE`]).
    pub(crate) fn set_namespace_types(&mut self, types: Vec<(u32, u32)>) {
        self.namespace_types = types;
    }

    /// Say `mqes` in CAP.MQES, 1 to that of [`CAP`]: the most entries of
    /// an I/O queue, counted from 0.
    pub(crate) fn set_mqes(&mut self, mqes: u32) {
        self.max_entries = mqes.clamp(1, MAX_ENTRIES - 1) + 1;
    }

    /// The same controller, which completes the vendor commands that
    /// Apple's driver of the ANS2 sends while it starts (card #2782, stop
    /// S5, seen on our model): the admin opcodes [`APPLE_ADMIN`], of which
    /// 0xd8 is what the driver's own log calls its tunnel command and
    /// uses to send the time, and set features of [`APPLE_FEATURE`]. No
    /// public source says what they carry, so the model completes them
    /// with success, writes no data and keeps nothing (mark D). Without
    /// the first the driver fails the start of the controller and
    /// repeats it.
    pub fn with_apple_vendor_commands(mut self) -> Self {
        self.apple_vendor = true;
        self
    }

    /// The same controller with a namespace of 4096-byte blocks, the
    /// format of the M1's own disk (card Z16: m1n1's chainloader and the
    /// installer's partition tables count in blocks of 4096 bytes).
    pub fn with_4k_blocks(mut self) -> Result<Self, DeviceError> {
        if self.disk.size() < 4096 {
            return Err(DeviceError::State("an NVMe namespace needs a block".into()));
        }
        self.lba_format = 4;
        Ok(self)
    }

    /// The same controller with MDTS `mdts` in identify controller, which is
    /// also the limit that it holds a read and a write to (card #2927).
    pub fn with_mdts(mut self, mdts: u8) -> Self {
        self.mdts = mdts;
        self
    }

    /// Note each command of the linear queues in `recorder` (card #2927).
    pub(crate) fn set_recorder(&mut self, recorder: Option<Arc<dyn CommandRecorder>>) {
        self.cqs.lock().recorder = recorder;
    }

    /// Make the linear queues sync the image on a thread of its own, and
    /// write to it on another where it has a writer. Each calls `wake` when
    /// the host returned (cards #2865 and #2996). The owner then calls
    /// [`Nvme::advance_flush`], which posts the completions. While a sync
    /// runs, the reads of the I/O queues run, and so do the writes of an
    /// image with a writer ([`vmlab_disk::DiskImage::writer`]). Every other
    /// I/O command waits ([`Linear::Wait`]). A sync or a write of the host's
    /// storage can take seconds, and a guest whose processes all wait for
    /// a read behind it sleeps meanwhile with every CPU idle, as
    /// virtio-blk's did before card #1625.
    pub(crate) fn set_flush_wake(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.writes = match self.disk.writer() {
            Ok(writer) => writer.and_then(|writer| Writes::new(writer, wake.clone()).ok()),
            Err(_) => None,
        };
        self.flush_wake = Some(wake);
    }

    /// Post what ended, and take the flush in flight on once its sync has
    /// returned, or, with `wait`, once it returns: its next sync, or its end.
    pub(crate) fn advance_flush(&mut self, wait: bool) -> Advance {
        self.collect_writes();
        loop {
            let Some(flushing) = self.flushing.as_mut() else {
                return Advance::Pending;
            };
            if wait && let Some(thread) = flushing.thread.take() {
                let _ = thread.join();
            }
            let Some(synced) = flushing.result.lock().take() else {
                return Advance::Pending;
            };
            // The image may have changed since, so its steps end here.
            let abandoned = flushing.waiters.is_empty();
            if let Some(thread) = flushing.thread.take() {
                let _ = thread.join();
            }
            let done = match synced.map_err(vmlab_disk::Error::from).and_then(
                |()| match abandoned {
                    true => Ok(vmlab_disk::FlushStep::Done),
                    false => self.disk.flush_continue(),
                },
            ) {
                Ok(vmlab_disk::FlushStep::Sync(job)) => {
                    self.run_sync(job);
                    continue;
                }
                Ok(vmlab_disk::FlushStep::Done) => true,
                Err(error) if abandoned => {
                    log::warn!(
                        "{}: abandoned disk sync failed: {error}. Writes may be missing from the disk, and the next flush fails",
                        self.id
                    );
                    false
                }
                Err(_) => false,
            };
            let waiters = self.flushing.take().map_or(Vec::new(), |f| f.waiters);
            self.sync_ended(waiters, done);
            self.start_sync();
            self.post_ended();
            return Advance::Done;
        }
    }

    /// Take the writes that returned, and post what ended. One that must be
    /// durable waits for a sync that starts now or later.
    fn collect_writes(&mut self) {
        if let Some(writes) = &self.writes {
            let done = std::mem::take(&mut writes.state.0.lock().done);
            for (job, written) in done {
                if let Some(blocks) = job.blocks
                    && written
                {
                    self.counters.writes += 1;
                    self.counters.blocks_written += blocks;
                }
                if written && (job.fua || !self.features.write_cache) {
                    self.to_sync.push(job.waiter);
                } else {
                    self.end(
                        job.waiter,
                        if written {
                            status::SUCCESS
                        } else {
                            status::INTERNAL
                        },
                    );
                }
            }
        }
        self.start_sync();
        self.post_ended();
    }

    /// The command ended. [`Nvme::post_ended`] posts its completion.
    fn end(&mut self, waiter: Waiter, status: u16) {
        self.ended.push_back(Ended {
            sqid: waiter.sqid as u8,
            cid: waiter.cid,
            status,
        });
    }

    /// Whether a sync of the image runs.
    pub(crate) fn syncing(&self) -> bool {
        self.flushing.is_some()
    }

    /// Wait for the writes in flight, and post what ended.
    pub(crate) fn finish_writes(&mut self) {
        if let Some(writes) = &self.writes {
            writes.wait();
        }
        self.collect_writes();
    }

    /// Post the completions of what ended, in the order of each completion
    /// queue. A full queue keeps the rest of its own: one entry more would
    /// make it look empty.
    fn post_ended(&mut self) {
        for ended in std::mem::take(&mut self.ended) {
            let sqid = usize::from(ended.sqid);
            if let Some(sq) = self.sqs[sqid] {
                let cqid = usize::from(sq.cqid);
                if self.cqs.lock().queues[cqid].is_some_and(|cq| cq.full()) {
                    self.ended.push_back(ended);
                    continue;
                }
                self.complete(cqid, sqid as u16, sq.head, ended.cid, 0, ended.status);
            }
        }
    }

    /// The sync that `waiters` waited for ended. A sync that fails can fail
    /// the next flush too ([`SyncErrors`], card #2996).
    fn sync_ended(&mut self, waiters: Vec<Waiter>, synced: bool) {
        self.failed_syncs += u64::from(!synced);
        let flushed = self
            .sync_errors
            .ended(synced, waiters.iter().any(|waiter| waiter.flush));
        for waiter in waiters {
            let durable = if waiter.flush {
                flushed
            } else {
                waiter.failed_syncs == self.failed_syncs
            };
            self.end(waiter, sync_status(durable));
        }
    }

    /// Whether the next flush fails for a sync before it, for the owner's
    /// snapshot.
    pub(crate) fn sync_lost(&self) -> bool {
        self.sync_errors.lost()
    }

    /// Put back what [`Nvme::sync_lost`] gave. The state does not say whether
    /// the guest wrote since the last sync, so this takes it that it did.
    pub(crate) fn restore_sync_lost(&mut self, lost: bool) {
        self.sync_errors = SyncErrors::default();
        self.sync_errors.set_lost(lost);
        self.sync_errors.wrote();
    }

    /// What ended and waits for its completion, for the owner's snapshot:
    /// the state of the controller does not hold it.
    pub(crate) fn ended(&self) -> &VecDeque<Ended> {
        &self.ended
    }

    /// Put back what [`Nvme::ended`] gave, after the restore of the
    /// controller. The caller has checked the queue identifiers.
    pub(crate) fn restore_ended(&mut self, ended: VecDeque<Ended>) {
        self.flushing = None;
        self.to_sync.clear();
        self.abandon_writes();
        self.ended = ended;
    }

    /// Let the writes in flight end, before the guest can write again, and
    /// forget every completion that was not posted.
    fn abandon_writes(&mut self) {
        if let Some(writes) = &self.writes {
            writes.wait();
            writes.state.0.lock().done.clear();
        }
        self.ended.clear();
    }

    /// Complete `waiter` after a sync of the image that begins now or later:
    /// on the linear queues of a controller with a wake it completes when
    /// the sync returned, else the sync runs here.
    fn sync(&mut self, waiter: Waiter) -> Outcome {
        if self.linear && self.flush_wake.is_some() {
            self.to_sync.push(waiter);
            self.start_sync();
            self.post_ended();
            return Outcome::Held;
        }
        while self.flushing.is_some() {
            self.advance_flush(true);
        }
        self.sync_errors.started(false);
        let synced = self.disk.flush().is_ok();
        self.failed_syncs += u64::from(!synced);
        let flushed = self.sync_errors.ended(synced, waiter.flush);
        done(sync_status(if waiter.flush {
            flushed
        } else {
            waiter.failed_syncs == self.failed_syncs
        }))
    }

    /// Start one sync for every command that waits for one, unless a sync
    /// runs: they then wait for the sync after it.
    fn start_sync(&mut self) {
        if self.flushing.is_some() || self.to_sync.is_empty() {
            return;
        }
        let waiters = std::mem::take(&mut self.to_sync);
        let in_flight = self.writes.as_ref().is_some_and(Writes::in_flight);
        self.sync_errors.started(in_flight);
        match self.disk.flush_start() {
            Ok(vmlab_disk::FlushStep::Sync(job)) => {
                self.flushing = Some(Flushing {
                    waiters,
                    result: Arc::default(),
                    thread: None,
                });
                self.run_sync(job);
            }
            Ok(vmlab_disk::FlushStep::Done) => self.sync_ended(waiters, true),
            Err(_) => self.sync_ended(waiters, false),
        }
    }

    fn waiter(&self, sqid: usize, cid: u16, flush: bool) -> Waiter {
        Waiter {
            sqid,
            cid,
            flush,
            failed_syncs: self.failed_syncs,
        }
    }

    /// Submission queue `qid` goes, and its commands with it: none completes
    /// in a queue that gets its number later.
    fn forget_queue(&mut self, qid: usize) {
        self.to_sync.retain(|waiter| waiter.sqid != qid);
        if let Some(flushing) = &mut self.flushing {
            flushing.waiters.retain(|waiter| waiter.sqid != qid);
        }
        self.ended.retain(|ended| usize::from(ended.sqid) != qid);
    }

    /// Run the sync of the flush in flight on a thread of its own, which
    /// calls the wake when the sync returned. Where no thread starts, it
    /// runs here.
    fn run_sync(&mut self, job: vmlab_disk::SyncJob) {
        let Some(flushing) = self.flushing.as_mut() else {
            return;
        };
        let result = flushing.result.clone();
        let wake = self.flush_wake.clone();
        let recorder = self.cqs.lock().recorder.clone();
        let job = Arc::new(Mutex::new(Some(job)));
        let run = {
            let job = job.clone();
            move || {
                if let Some(job) = job.lock().take() {
                    let began = std::time::Instant::now();
                    if let Some(recorder) = &recorder {
                        recorder.syncing();
                    }
                    let synced = job.run();
                    if let Some(recorder) = recorder {
                        recorder.synced(began.elapsed());
                    }
                    *result.lock() = Some(synced);
                }
                if let Some(wake) = wake {
                    wake();
                }
            }
        };
        match std::thread::Builder::new()
            .name("nvme-flush".into())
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

    // ---- the platform front of card Z11 --------------------------------

    /// Linear submission queues on or off.
    pub(crate) fn set_linear(&mut self, on: bool) {
        self.linear = on;
    }

    /// Whether the controller is enabled and has not failed (CSTS.RDY and
    /// not CSTS.CFS).
    pub(crate) fn ready(&self) -> bool {
        self.csts & 3 == 1
    }

    /// CC.EN cleared from outside the registers: the coprocessor that is
    /// the controller stopped.
    pub(crate) fn disable(&mut self) {
        self.controller_reset();
    }

    /// A read of the controller's registers and doorbells, at the offsets
    /// of BAR0 below the MSI-X table.
    pub(crate) fn registers_read(&self, offset: u64, data: &mut [u8]) {
        if offset < 0x1000 {
            self.register_read(offset, data);
        } else {
            data.fill(0);
        }
    }

    /// A write of the controller's registers and doorbells.
    pub(crate) fn registers_write(&mut self, offset: u64, data: &[u8]) {
        if offset < MSIX_TABLE {
            self.register_write(offset, data);
        }
    }

    /// Run the command in slot `tag` of submission queue `qid` (linear
    /// submission): the entry at `tag` of the queue, with the opcode and
    /// the PRPs of `tcb`. Without a TCB the NVMMU refuses the command: it
    /// completes with Internal Error. The TCB's opcode is not compared:
    /// m1n1 writes 0 there for every command (card Z16).
    /// With `null_check`, a TCB with a PRP of zero completes with Invalid
    /// Field (the chicken bit of Linux's `apple.c`). Both statuses are
    /// vmlab-hv's own (mark D).
    ///
    /// `waited` says that the command waited for a flush that has ended, and
    /// that every flush in flight now started after that. A flush among such
    /// commands then shares the sync in flight: the guest sent it before the
    /// sync began, so the sync covers every write that completed before the
    /// guest sent it (card #2996).
    pub(crate) fn linear_submit(
        &mut self,
        qid: usize,
        tag: u32,
        tcb: Option<Tcb>,
        null_check: bool,
        waited: bool,
    ) -> Linear {
        if !self.ready() || qid > IO_QUEUES {
            return Linear::Ignored;
        }
        let Some(sq) = self.sqs[qid] else {
            return Linear::Ignored;
        };
        if tag >= sq.size {
            return Linear::Ignored;
        }
        self.post_ended();
        let cqid = usize::from(sq.cqid);
        let Some(cq) = self.cqs.lock().queues[cqid] else {
            return Linear::Ignored;
        };
        if cq.full() {
            return Linear::Full;
        }
        let mut entry = [0; 64];
        if self
            .dma_read(sq.base + u64::from(tag) * 64, &mut entry)
            .is_err()
        {
            self.csts |= 0x2;
            return Linear::Done;
        }
        let mut command = Command::parse(&entry);
        if let Some(recorder) = &self.cqs.lock().recorder {
            let count = if command.opcode == 0x09 {
                command.cdw[0] & 0xff
            } else {
                command.cdw[2] & 0xffff
            };
            let shape = Shape {
                nsid: command.nsid,
                count: count as u16,
                zero_prps: tcb.map_or([true; 2], |tcb| [tcb.prp1 == 0, tcb.prp2 == 0]),
                fua: matches!(command.opcode, 0x01 | 0x08) && command.fua(),
            };
            recorder.start(qid, tag, command.opcode, command.cid, shape);
        }
        if qid != 0
            && let Some(flushing) = self.flushing.as_mut()
        {
            match command.opcode {
                0x02 => {}
                0x00 if waited
                    && tcb.is_some()
                    && !null_check
                    && matches!(command.nsid, 1 | 0xffff_ffff) =>
                {
                    flushing.waiters.push(Waiter {
                        sqid: qid,
                        cid: command.cid,
                        flush: true,
                        failed_syncs: self.failed_syncs,
                    });
                    return Linear::Done;
                }
                0x00 => return Linear::Wait,
                _ if self.writes.is_some() || flushing.waiters.is_empty() => {}
                _ => return Linear::Wait,
            }
        }
        let outcome = match tcb {
            None => done(status::INTERNAL),
            Some(tcb) if null_check && (tcb.prp1 == 0 || tcb.prp2 == 0) => {
                done(status::INVALID_FIELD)
            }
            Some(tcb) => {
                command.prp1 = tcb.prp1;
                command.prp2 = tcb.prp2;
                if qid == 0 {
                    self.admin(&command)
                } else {
                    self.io(qid, &command)
                }
            }
        };
        if let Outcome::Done(result, status) = outcome {
            let head = self.sqs[qid].map_or(0, |sq| sq.head);
            self.complete(cqid, qid as u16, head, command.cid, result, status);
        }
        Linear::Done
    }

    fn power_on(&mut self) {
        self.config = power_on_config();
        self.aqa = 0;
        self.asq = 0;
        self.acq = 0;
        self.table = [[0, 0, 0, 1]; VECTORS];
        self.pending = [false; VECTORS];
        self.features = Features::default();
        // `sync_errors` stays, as in the other disk models. A flush covers
        // every write that completed before it, also one from before the
        // reset, and the image is still the same open file.
        self.controller_reset();
    }

    /// CC.EN cleared: the queues, the held commands, INTMS, CC and CSTS go.
    /// AQA, ASQ and ACQ stay, and so do the features.
    fn controller_reset(&mut self) {
        // The guest gives up the flush in flight. The next flush waits for its
        // sync, which can fail, and starts the steps again.
        if let Some(flushing) = &mut self.flushing {
            flushing.waiters.clear();
        }
        self.to_sync.clear();
        self.abandon_writes();
        self.sqs = [None; IO_QUEUES + 1];
        {
            let mut cqs = self.cqs.lock();
            cqs.queues = [None; IO_QUEUES + 1];
            cqs.mask = 0;
            if let Some(recorder) = &cqs.recorder {
                recorder.reset();
            }
        }
        self.events = 0;
        self.cc = 0;
        self.csts = 0;
        self.update_interrupts();
    }

    fn blocks(&self) -> u64 {
        self.disk.size() / self.block()
    }

    /// The size of a block of the namespace.
    fn block(&self) -> u64 {
        if self.lba_format == 4 { 4096 } else { 512 }
    }

    fn page_size(&self) -> u64 {
        4096 << ((self.cc >> 7) & 0xf)
    }

    fn msix_control(&self) -> u16 {
        le16(&self.config[CAP_MSIX + 2..])
    }
    fn msix_enabled(&self) -> bool {
        self.msix_control() & 0x8000 != 0
    }

    // ---- interrupts ------------------------------------------------------

    /// Recompute INTx: a completion queue with interrupts on, entries the
    /// host has not consumed, and its vector clear in INTMS.
    fn update_interrupts(&mut self) {
        let mut cqs = self.cqs.lock();
        cqs.intx_enabled = !self.msix_enabled();
        cqs.pin_enabled = self.config[5] & 0x04 == 0;
        let level = cqs.update_line();
        self.config[6] = 0x10 | if level { 0x08 } else { 0 };
    }

    pub(crate) fn completion_queues(&self) -> Arc<Mutex<CompletionQueues>> {
        self.cqs.clone()
    }

    /// A completion queue with interrupts on received an entry.
    fn notify(&mut self, vector: u16) {
        if !self.msix_enabled() {
            self.update_interrupts();
            return;
        }
        let vector = usize::from(vector);
        if vector >= VECTORS {
            return;
        }
        self.pending[vector] = true;
        self.deliver(vector);
    }

    fn deliver(&mut self, vector: usize) {
        let masked = self.msix_control() & 0x4000 != 0 || self.table[vector][3] & 1 != 0;
        if !self.pending[vector] || !self.msix_enabled() || masked {
            return;
        }
        self.pending[vector] = false;
        let entry = self.table[vector];
        self.msi.signal(MsiMessage {
            address: u64::from(entry[0]) | u64::from(entry[1]) << 32,
            data: entry[2],
        });
    }

    fn deliver_all(&mut self) {
        for vector in 0..VECTORS {
            self.deliver(vector);
        }
    }

    // ---- DMA -----------------------------------------------------------

    fn dma_read(&self, address: u64, bytes: &mut [u8]) -> Result<(), u16> {
        self.memory
            .read_slice(bytes, GuestAddress(address))
            .map_err(|_| status::DATA_TRANSFER)
    }

    fn dma_write(&self, address: u64, bytes: &[u8]) -> Result<(), u16> {
        self.memory
            .write_slice(bytes, GuestAddress(address))
            .map_err(|_| status::DATA_TRANSFER)
    }

    /// The guest-memory segments that PRP1 and PRP2 name for `len` bytes
    /// (section 4.3 of the base specification).
    fn prps(&self, prp1: u64, prp2: u64, len: u64) -> Result<Vec<(u64, u64)>, u16> {
        let page = self.page_size();
        let first = len.min(page - prp1 % page);
        let mut segments = vec![(prp1, first)];
        let mut left = len - first;
        if left == 0 {
            return Ok(segments);
        }
        if left <= page {
            if !prp2.is_multiple_of(page) {
                return Err(status::INVALID_PRP_OFFSET);
            }
            segments.push((prp2, left));
            return Ok(segments);
        }
        if !prp2.is_multiple_of(8) {
            return Err(status::INVALID_PRP_OFFSET);
        }
        let mut list = prp2;
        while left > 0 {
            let mut entry = [0; 8];
            self.dma_read(list, &mut entry)?;
            let entry = u64::from_le_bytes(entry);
            // The last entry of a list page points to the next list page
            // while more than one page is left. The link names the start of
            // a page, so each list page after the first gives at least one
            // data page before its own link: a list that links to itself
            // cannot hold the loop.
            if (list + 8).is_multiple_of(page) && left > page {
                if !entry.is_multiple_of(page) {
                    return Err(status::INVALID_PRP_OFFSET);
                }
                list = entry;
                continue;
            }
            if entry % page != 0 {
                return Err(status::INVALID_PRP_OFFSET);
            }
            let take = left.min(page);
            segments.push((entry, take));
            left -= take;
            list += 8;
        }
        Ok(segments)
    }

    fn write_data(&self, command: &Command, data: &[u8]) -> Result<(), u16> {
        let mut offset = 0;
        for (address, len) in self.prps(command.prp1, command.prp2, data.len() as u64)? {
            let len = len as usize;
            self.dma_write(address, &data[offset..offset + len])?;
            offset += len;
        }
        Ok(())
    }

    fn read_data(&self, command: &Command, data: &mut [u8]) -> Result<(), u16> {
        let mut offset = 0;
        for (address, len) in self.prps(command.prp1, command.prp2, data.len() as u64)? {
            let len = len as usize;
            self.dma_read(address, &mut data[offset..offset + len])?;
            offset += len;
        }
        Ok(())
    }

    // ---- registers -----------------------------------------------------

    /// The controller registers from 0 to 0x40 as bytes.
    fn register_bytes(&self) -> [u8; 0x40] {
        let mut r = [0; 0x40];
        let intms = self.cqs.lock().mask;
        let cap = CAP & !0xffff | u64::from(self.max_entries - 1);
        r[0..8].copy_from_slice(&cap.to_le_bytes());
        r[8..12].copy_from_slice(&VS.to_le_bytes());
        r[0x0c..0x10].copy_from_slice(&intms.to_le_bytes());
        r[0x10..0x14].copy_from_slice(&intms.to_le_bytes());
        r[0x14..0x18].copy_from_slice(&self.cc.to_le_bytes());
        r[0x1c..0x20].copy_from_slice(&self.csts.to_le_bytes());
        r[0x24..0x28].copy_from_slice(&self.aqa.to_le_bytes());
        r[0x28..0x30].copy_from_slice(&self.asq.to_le_bytes());
        r[0x30..0x38].copy_from_slice(&self.acq.to_le_bytes());
        r
    }

    fn register_read(&self, offset: u64, data: &mut [u8]) {
        data.fill(0);
        let bytes = self.register_bytes();
        for (i, byte) in data.iter_mut().enumerate() {
            if let Some(value) = bytes.get(offset as usize + i) {
                *byte = *value;
            }
        }
    }

    fn register_write(&mut self, offset: u64, data: &[u8]) {
        if offset >= 0x1000 {
            if data.len() >= 4 || offset.is_multiple_of(4) {
                let mut value = [0; 4];
                let len = data.len().min(4);
                value[..len].copy_from_slice(&data[..len]);
                self.doorbell(offset - 0x1000, u32::from_le_bytes(value));
            }
            return;
        }
        if data.len() == 8 && offset.is_multiple_of(8) {
            self.register_write32(offset, le32(data));
            self.register_write32(offset + 4, le32(&data[4..]));
            return;
        }
        // A narrower write merges into its dword.
        let base = offset & !3;
        let mut dword = [0; 4];
        self.register_read(base, &mut dword);
        let start = (offset - base) as usize;
        let len = data.len().min(4 - start);
        dword[start..start + len].copy_from_slice(&data[..len]);
        self.register_write32(base, u32::from_le_bytes(dword));
    }

    fn register_write32(&mut self, offset: u64, value: u32) {
        match offset {
            0x0c => {
                self.cqs.lock().set_mask(value, true);
                self.update_interrupts();
            }
            0x10 => {
                self.cqs.lock().set_mask(value, false);
                self.update_interrupts();
            }
            0x14 => self.write_cc(value),
            0x24 => self.aqa = value,
            0x28 => self.asq = (self.asq & !0xffff_ffff) | u64::from(value),
            0x2c => self.asq = (self.asq & 0xffff_ffff) | u64::from(value) << 32,
            0x30 => self.acq = (self.acq & !0xffff_ffff) | u64::from(value),
            0x34 => self.acq = (self.acq & 0xffff_ffff) | u64::from(value) << 32,
            _ => {}
        }
    }

    fn write_cc(&mut self, value: u32) {
        let was = self.cc & 1 != 0;
        let now = value & 1 != 0;
        match (was, now) {
            (true, false) => self.controller_reset(),
            (false, true) => {
                self.cc = value;
                self.enable();
            }
            _ => self.cc = value,
        }
        if self.cc & 1 != 0 {
            // A shutdown completes at once: no command is ever in flight.
            self.csts = (self.csts & !0xc) | if self.cc & 0xc000 != 0 { 0x8 } else { 0 };
        }
    }

    fn enable(&mut self) {
        let sq_entries = (self.aqa & 0xfff) + 1;
        let cq_entries = ((self.aqa >> 16) & 0xfff) + 1;
        let mps = (self.cc >> 7) & 0xf;
        let valid = self.asq != 0
            && self.acq != 0
            && self.asq & 0xfff == 0
            && self.acq & 0xfff == 0
            && sq_entries >= 2
            && cq_entries >= 2
            && u64::from(mps) <= (CAP >> 52) & 0xf;
        if !valid {
            self.csts = 0x2;
            return;
        }
        self.sqs[0] = Some(Sq {
            base: self.asq,
            size: sq_entries,
            head: 0,
            tail: 0,
            cqid: 0,
        });
        self.cqs.lock().queues[0] = Some(Cq {
            base: self.acq,
            size: cq_entries,
            head: 0,
            tail: 0,
            phase: true,
            interrupts: true,
            vector: 0,
        });
        self.csts = 1;
    }

    // ---- queues --------------------------------------------------------

    fn doorbell(&mut self, offset: u64, value: u32) {
        if self.csts & 1 == 0 || self.csts & 2 != 0 || !offset.is_multiple_of(4) {
            return;
        }
        let qid = (offset / 8) as usize;
        if qid > IO_QUEUES {
            return;
        }
        if offset.is_multiple_of(8) {
            if self.linear {
                return;
            }
            let Some(sq) = self.sqs[qid].as_mut() else {
                return;
            };
            if value >= sq.size {
                return;
            }
            sq.tail = value;
            self.process(qid);
        } else {
            if !self.cqs.lock().set_head(qid, value) {
                return;
            }
            self.update_interrupts();
            // A full queue held its submission queues back.
            for sqid in 0..=IO_QUEUES {
                if self.sqs[sqid].is_some_and(|sq| usize::from(sq.cqid) == qid) {
                    self.process(sqid);
                }
            }
        }
    }

    /// Run the commands of submission queue `sqid` up to its tail, as many
    /// as its completion queue has room for. The completions are posted
    /// after the batch, each with the head the batch left, as QEMU's do.
    fn process(&mut self, sqid: usize) {
        if self.linear {
            return;
        }
        loop {
            let Some(sq) = self.sqs[sqid] else {
                return;
            };
            let cqid = usize::from(sq.cqid);
            let Some(cq) = self.cqs.lock().queues[cqid] else {
                return;
            };
            let room = (cq.head + cq.size - cq.tail - 1) % cq.size;
            let mut finished = Vec::new();
            let mut head = sq.head;
            while head != sq.tail && (finished.len() as u32) < room {
                let mut entry = [0; 64];
                if self
                    .dma_read(sq.base + u64::from(head) * 64, &mut entry)
                    .is_err()
                {
                    // The queue is unreadable: the controller fails.
                    self.csts |= 0x2;
                    return;
                }
                head = (head + 1) % sq.size;
                if let Some(sq) = self.sqs[sqid].as_mut() {
                    sq.head = head;
                }
                let command = Command::parse(&entry);
                let outcome = if sqid == 0 {
                    self.admin(&command)
                } else {
                    self.io(sqid, &command)
                };
                if let Outcome::Done(result, status) = outcome {
                    finished.push((command.cid, result, status));
                }
                if self.csts & 1 == 0 || self.sqs[sqid].is_none() {
                    break;
                }
            }
            if finished.is_empty() {
                return;
            }
            for (cid, result, status) in finished {
                self.complete(cqid, sqid as u16, head, cid, result, status);
            }
            if self.csts & 1 == 0 {
                return;
            }
        }
    }

    fn complete(&mut self, cqid: usize, sqid: u16, head: u32, cid: u16, result: u32, status: u16) {
        let mut cqs = self.cqs.lock();
        let Some(cq) = cqs.queues[cqid].as_mut() else {
            return;
        };
        let mut entry = [0; 16];
        entry[0..4].copy_from_slice(&result.to_le_bytes());
        entry[8..10].copy_from_slice(&(head as u16).to_le_bytes());
        entry[10..12].copy_from_slice(&sqid.to_le_bytes());
        entry[12..14].copy_from_slice(&cid.to_le_bytes());
        entry[14..16].copy_from_slice(&(status << 1 | u16::from(cq.phase)).to_le_bytes());
        if self
            .dma_write(cq.base + u64::from(cq.tail) * 16, &entry)
            .is_err()
        {
            self.csts |= 0x2;
            return;
        }
        cq.tail = (cq.tail + 1) % cq.size;
        if cq.tail == 0 {
            cq.phase = !cq.phase;
        }
        let interrupt = cq.interrupts.then_some(cq.vector);
        if let Some(recorder) = &cqs.recorder {
            recorder.complete(usize::from(sqid), cid, status);
        }
        drop(cqs);
        if let Some(vector) = interrupt {
            self.notify(vector);
        }
    }

    // ---- admin commands ------------------------------------------------

    fn admin(&mut self, command: &Command) -> Outcome {
        match command.opcode {
            0x00 => self.delete_sq(command),
            0x01 => self.create_sq(command),
            0x02 => self.get_log(command),
            0x04 => self.delete_cq(command),
            0x05 => self.create_cq(command),
            0x06 => self.identify(command),
            0x08 => {
                let sqid = (command.cdw[0] & 0xffff) as usize;
                // DW0 bit 0: not aborted. Every command has completed by the
                // time an abort runs.
                if sqid > IO_QUEUES || self.sqs[sqid].is_none() {
                    Outcome::Done(1, status::INVALID_FIELD)
                } else {
                    Outcome::Done(1, status::SUCCESS)
                }
            }
            0x09 => self.set_features(command),
            0x0a => self.get_features(command),
            0x0c => {
                if self.events < AER_LIMIT {
                    self.events += 1;
                    Outcome::Held
                } else {
                    done(status::AER_LIMIT)
                }
            }
            opcode if self.apple_vendor && APPLE_ADMIN.contains(&opcode) => done(status::SUCCESS),
            _ => done(status::INVALID_OPCODE),
        }
    }

    fn create_cq(&mut self, command: &Command) -> Outcome {
        let qid = (command.cdw[0] & 0xffff) as usize;
        let size = (command.cdw[0] >> 16) + 1;
        let flags = command.cdw[1];
        let vector = (flags >> 16) as u16;
        if qid == 0 || qid > IO_QUEUES || self.cqs.lock().queues[qid].is_some() {
            return done(status::INVALID_QID);
        }
        if !(2..=self.max_entries).contains(&size) {
            return done(status::INVALID_QSIZE);
        }
        if usize::from(vector) >= VECTORS {
            return done(status::INVALID_VECTOR);
        }
        if flags & 1 == 0 || command.prp1 == 0 || !command.prp1.is_multiple_of(self.page_size()) {
            return done(status::INVALID_FIELD);
        }
        self.cqs.lock().queues[qid] = Some(Cq {
            base: command.prp1,
            size,
            head: 0,
            tail: 0,
            phase: true,
            interrupts: flags & 2 != 0,
            vector,
        });
        done(status::SUCCESS)
    }

    fn create_sq(&mut self, command: &Command) -> Outcome {
        let qid = (command.cdw[0] & 0xffff) as usize;
        let size = (command.cdw[0] >> 16) + 1;
        let flags = command.cdw[1];
        let cqid = (flags >> 16) as usize;
        if qid == 0 || qid > IO_QUEUES || self.sqs[qid].is_some() {
            return done(status::INVALID_QID);
        }
        if cqid == 0 || cqid > IO_QUEUES || self.cqs.lock().queues[cqid].is_none() {
            return done(status::INVALID_CQ);
        }
        if !(2..=self.max_entries).contains(&size) {
            return done(status::INVALID_QSIZE);
        }
        if flags & 1 == 0 || command.prp1 == 0 || !command.prp1.is_multiple_of(self.page_size()) {
            return done(status::INVALID_FIELD);
        }
        self.sqs[qid] = Some(Sq {
            base: command.prp1,
            size,
            head: 0,
            tail: 0,
            cqid: cqid as u16,
        });
        done(status::SUCCESS)
    }

    fn delete_sq(&mut self, command: &Command) -> Outcome {
        let qid = (command.cdw[0] & 0xffff) as usize;
        if qid == 0 || qid > IO_QUEUES || self.sqs[qid].is_none() {
            return done(status::INVALID_QID);
        }
        self.finish_writes();
        self.forget_queue(qid);
        self.sqs[qid] = None;
        done(status::SUCCESS)
    }

    fn delete_cq(&mut self, command: &Command) -> Outcome {
        let qid = (command.cdw[0] & 0xffff) as usize;
        if qid == 0 || qid > IO_QUEUES || self.cqs.lock().queues[qid].is_none() {
            return done(status::INVALID_CQ);
        }
        if self.sqs[1..]
            .iter()
            .flatten()
            .any(|sq| usize::from(sq.cqid) == qid)
        {
            return done(status::INVALID_DELETION);
        }
        self.cqs.lock().queues[qid] = None;
        self.update_interrupts();
        done(status::SUCCESS)
    }

    fn identify(&mut self, command: &Command) -> Outcome {
        let cns = command.cdw[0] & 0xff;
        let csi = command.cdw[1] >> 24;
        let nsid = command.nsid;
        let namespaces = self.namespaces;
        let small = self.m1_store.as_ref().and_then(|_| m1_store::blocks(nsid));
        let mut data = vec![0; 4096];
        let namespace = |data: &mut Vec<u8>| -> Result<(), u16> {
            match nsid {
                1 => Ok(()),
                _ if small.is_some() => Ok(()),
                n if n >= 2 && n <= namespaces => {
                    data.fill(0);
                    Err(status::SUCCESS)
                }
                _ => Err(status::INVALID_NAMESPACE),
            }
        };
        let result = match (cns, csi) {
            (0x00, _) => namespace(&mut data).map(|()| {
                if let Some(blocks) = small {
                    Self::identify_namespace(&mut data, blocks, 4, false);
                } else {
                    let (blocks, read_only) = (self.blocks(), self.disk.read_only());
                    Self::identify_namespace(&mut data, blocks, self.lba_format, read_only);
                }
                if self.m1_store.is_some() {
                    // NVMCAP, the bytes of the namespace.
                    let bytes = self.namespace_bytes(nsid);
                    data[48..64].copy_from_slice(&bytes.to_le_bytes());
                    if let Some((_, kind)) = self.namespace_types.iter().find(|(n, _)| *n == nsid) {
                        data[m1_store::TYPE..][..4].copy_from_slice(&kind.to_le_bytes());
                    }
                }
            }),
            (0x01, _) => {
                self.identify_controller(&mut data);
                Ok(())
            }
            (0x02, _) | (0x07, 0) => {
                if nsid >= 0xffff_fffe {
                    Err(status::INVALID_NAMESPACE)
                } else {
                    // The active namespaces after `nsid`.
                    let active: &[u32] = match self.m1_store {
                        Some(_) => &[1, m1_store::PANIC_LOG, m1_store::EAN],
                        None => &[1],
                    };
                    let after = active.iter().filter(|&&n| n > nsid);
                    for (at, n) in after.enumerate() {
                        data[4 * at..4 * at + 4].copy_from_slice(&n.to_le_bytes());
                    }
                    Ok(())
                }
            }
            (0x03, _) => namespace(&mut data).map(|()| {
                // One descriptor: the command set, NVM.
                data[0] = 0x04;
                data[1] = 0x01;
            }),
            (0x05, 0) => namespace(&mut data).map(|()| {
                // The NVM command set's structure of namespace 1, as QEMU
                // presents it: two bytes of 8 and nothing else.
                data[0x10c] = 8;
                data[0x11c] = 8;
            }),
            (0x08, _) => namespace(&mut data),
            (0x06, 0) => {
                data[..12].copy_from_slice(&[
                    0x07, 0, 0, 0xff, 0xff, 0xff, 0x3f, 0, 0x01, 0xff, 0xbf, 0x3f,
                ]);
                Ok(())
            }
            (0x13, _) => {
                // The controller list: this one, controller 0.
                data[0] = 1;
                Ok(())
            }
            (0x1c, _) => {
                // The command set combinations: NVM only.
                data[0] = 1;
                Ok(())
            }
            _ => Err(status::INVALID_FIELD),
        };
        match result {
            Ok(()) | Err(status::SUCCESS) => done(
                self.write_data(command, &data)
                    .err()
                    .unwrap_or(status::SUCCESS),
            ),
            Err(status) => done(status),
        }
    }

    /// The size of an active namespace in bytes, as the capacity fields
    /// of both identify structures give it.
    fn namespace_bytes(&self, nsid: u32) -> u128 {
        match m1_store::blocks(nsid) {
            Some(blocks) => u128::from(blocks) * m1_store::BLOCK as u128,
            None => u128::from(self.blocks() * self.block()),
        }
    }

    fn identify_controller(&self, d: &mut [u8]) {
        let (vid, model) = self.identity;
        d[0..2].copy_from_slice(&vid.to_le_bytes());
        let ssvid: u16 = if vid == 0x1b36 { 0x1af4 } else { vid };
        d[2..4].copy_from_slice(&ssvid.to_le_bytes());
        d[4..24].copy_from_slice(&self.serial);
        ascii(&mut d[24..64], model.as_bytes());
        ascii(&mut d[64..72], b"1.0");
        d[72] = 6;
        d[73..76].copy_from_slice(&[0x00, 0x54, 0x52]);
        d[77] = self.mdts;
        d[80..84].copy_from_slice(&VS.to_le_bytes());
        let oaes: u32 = if self.event_notices { 0x100 } else { 0 };
        d[92..96].copy_from_slice(&oaes.to_le_bytes());
        d[96..100].copy_from_slice(&0x8000u32.to_le_bytes());
        d[111] = 1;
        d[258] = 3;
        d[259] = AER_LIMIT as u8 - 1;
        d[260] = 3;
        d[261] = 7;
        d[266..268].copy_from_slice(&WCTEMP.to_le_bytes());
        d[268..270].copy_from_slice(&CCTEMP.to_le_bytes());
        if self.m1_store.is_some() {
            // TNVMCAP. None is unallocated, so UNVMCAP stays 0.
            let total: u128 = (1..=self.namespaces).map(|n| self.namespace_bytes(n)).sum();
            d[280..296].copy_from_slice(&total.to_le_bytes());
            let gigabytes = total.div_ceil(1_000_000_000).min(u16::MAX.into()) as u16;
            d[m1_store::NAND_GB..][..2].copy_from_slice(&gigabytes.to_le_bytes());
        }
        d[512] = 0x66;
        d[513] = 0x44;
        d[516..520].copy_from_slice(&self.namespaces.to_le_bytes());
        d[520..522].copy_from_slice(&ONCS.to_le_bytes());
        d[525] = 0x07;
        let nqn = b"nqn.2019-08.org.qemu:";
        let serial = self.serial.trim_ascii_end();
        d[768..768 + nqn.len()].copy_from_slice(nqn);
        d[768 + nqn.len()..768 + nqn.len() + serial.len()].copy_from_slice(serial);
        d[2048..2050].copy_from_slice(&0x09c4u16.to_le_bytes());
        d[2052..2056].copy_from_slice(&0x10u32.to_le_bytes());
        d[2056..2060].copy_from_slice(&4u32.to_le_bytes());
    }

    fn identify_namespace(d: &mut [u8], blocks: u64, lba_format: u8, read_only: bool) {
        for offset in [0, 8, 16] {
            d[offset..offset + 8].copy_from_slice(&blocks.to_le_bytes());
        }
        d[24] = 0x30;
        d[25] = 7;
        d[26] = lba_format;
        d[27] = 3;
        d[28] = 0x1f;
        d[0x44..0x46].copy_from_slice(&7u16.to_le_bytes());
        d[0x46..0x48].copy_from_slice(&7u16.to_le_bytes());
        d[99] = u8::from(read_only);
        for (index, (metadata, shift)) in [
            (0u16, 9u8),
            (8, 9),
            (16, 9),
            (64, 9),
            (0, 12),
            (8, 12),
            (16, 12),
            (64, 12),
        ]
        .into_iter()
        .enumerate()
        {
            let at = 0x80 + 4 * index;
            d[at..at + 2].copy_from_slice(&metadata.to_le_bytes());
            d[at + 2] = shift;
        }
    }

    fn get_log(&mut self, command: &Command) -> Outcome {
        let lid = command.cdw[0] & 0xff;
        let dwords = u64::from(command.cdw[0] >> 16) | u64::from(command.cdw[1] & 0xffff) << 16;
        let len = (dwords + 1) * 4;
        let offset = u64::from(command.cdw[2]) | u64::from(command.cdw[3]) << 32;
        let mut log = match lid {
            0x01 => vec![0; 64],
            0x02 => self.smart(),
            0x03 => {
                let mut log = vec![0; 512];
                log[0] = 1;
                ascii(&mut log[8..16], b"1.0");
                log
            }
            0x05 => Self::effects(),
            _ => return done(status::INVALID_FIELD),
        };
        if offset >= log.len() as u64 || offset % 4 != 0 {
            return done(status::INVALID_FIELD);
        }
        log.drain(..offset as usize);
        log.truncate(len.min(log.len() as u64) as usize);
        done(
            self.write_data(command, &log)
                .err()
                .unwrap_or(status::SUCCESS),
        )
    }

    fn smart(&self) -> Vec<u8> {
        let mut log = vec![0; 512];
        log[1..3].copy_from_slice(&TEMPERATURE.to_le_bytes());
        let units = |blocks: u64| blocks.div_ceil(1000) as u128;
        let c = self.counters;
        for (offset, value) in [
            (0x20, units(c.blocks_read)),
            (0x30, units(c.blocks_written)),
            (0x40, u128::from(c.reads)),
            (0x50, u128::from(c.writes)),
        ] {
            log[offset..offset + 16].copy_from_slice(&value.to_le_bytes());
        }
        log
    }

    /// The commands supported and effects log: the commands of this model.
    fn effects() -> Vec<u8> {
        let mut log = vec![0; 4096];
        for opcode in [0x00, 0x01, 0x02, 0x04, 0x05, 0x06, 0x08, 0x09, 0x0a, 0x0c] {
            log[4 * opcode] = 1;
        }
        // Flush, write, write zeroes and dataset management change the
        // namespace's contents.
        for (opcode, effects) in [(0x00, 3), (0x01, 3), (0x02, 1), (0x08, 3), (0x09, 3)] {
            log[0x400 + 4 * opcode] = effects;
        }
        log
    }

    fn set_features(&mut self, command: &Command) -> Outcome {
        let fid = command.cdw[0] & 0xff;
        let value = command.cdw[1];
        if self.apple_vendor && fid == APPLE_FEATURE {
            return done(status::SUCCESS);
        }
        let f = &mut self.features;
        match fid {
            0x01 => f.arbitration = value,
            0x02 => {
                if value & 0x1f != 0 {
                    return done(status::INVALID_FIELD);
                }
            }
            0x04 => {
                let threshold = value as u16;
                match (value >> 16) & 0x3f {
                    0x00 => f.temperature_over = threshold,
                    0x10 => f.temperature_under = threshold,
                    _ => return done(status::INVALID_FIELD),
                }
            }
            0x05 => {
                if command.nsid != 1 {
                    return done(status::INVALID_NAMESPACE);
                }
                f.error_recovery = value & 0xffff;
            }
            0x06 => {
                let was_on = std::mem::replace(&mut f.write_cache, value & 1 != 0);
                // The guest sends no flush for a cache that is off, so what
                // the cache holds becomes durable now.
                if was_on && value & 1 == 0 {
                    return self.sync(self.waiter(0, command.cid, true));
                }
            }
            0x07 => {
                if value & 0xffff == 0xffff || value >> 16 == 0xffff {
                    return done(status::INVALID_FIELD);
                }
                return Outcome::Done(Self::queue_count(), status::SUCCESS);
            }
            0x08 => f.coalescing = value & 0xffff,
            0x09 => {
                if (value & 0xffff) as usize >= VECTORS {
                    return done(status::INVALID_FIELD);
                }
            }
            0x0a => f.write_atomicity = value & 1,
            0x0b => f.async_events = value,
            _ => return done(status::INVALID_FIELD),
        }
        done(status::SUCCESS)
    }

    fn queue_count() -> u32 {
        let n = IO_QUEUES as u32 - 1;
        n << 16 | n
    }

    fn get_features(&mut self, command: &Command) -> Outcome {
        let fid = command.cdw[0] & 0xff;
        let f = self.features;
        let result = match fid {
            0x01 => f.arbitration,
            0x02 => 0,
            0x04 => match (command.cdw[1] >> 16) & 0x3f {
                0x00 => u32::from(f.temperature_over),
                0x10 => u32::from(f.temperature_under),
                _ => return done(status::INVALID_FIELD),
            },
            0x05 => {
                if command.nsid != 1 {
                    return done(status::INVALID_NAMESPACE);
                }
                f.error_recovery
            }
            0x06 => u32::from(f.write_cache),
            0x07 => Self::queue_count(),
            0x08 => f.coalescing,
            0x09 => {
                let vector = command.cdw[1] & 0xffff;
                if vector as usize >= VECTORS {
                    return done(status::INVALID_FIELD);
                }
                // Coalescing does not apply to the admin queue's vector.
                vector | u32::from(vector == 0) << 16
            }
            0x0a => f.write_atomicity,
            0x0b => f.async_events,
            _ => return done(status::INVALID_FIELD),
        };
        Outcome::Done(result, status::SUCCESS)
    }

    // ---- NVM commands --------------------------------------------------

    fn io(&mut self, sqid: usize, command: &Command) -> Outcome {
        if !matches!(command.opcode, 0x00 | 0x01 | 0x02 | 0x08 | 0x09) {
            return done(status::INVALID_OPCODE);
        }
        match command.nsid {
            1 => {}
            0xffff_ffff if command.opcode == 0x00 => {}
            n if self.m1_store.is_some() && m1_store::blocks(n).is_some() => {
                return done(self.m1_store_io(command));
            }
            n if n >= 2 && n <= self.namespaces => return done(status::INVALID_FIELD),
            _ => return done(status::INVALID_NAMESPACE),
        }
        if command.opcode == 0x00 {
            return self.sync(self.waiter(sqid, command.cid, true));
        }
        if command.opcode != 0x02 {
            self.sync_errors.wrote();
        }
        if self.linear && self.writes.is_some() && matches!(command.opcode, 0x01 | 0x08) {
            return match self.start_write(sqid, command) {
                Ok(()) => Outcome::Held,
                Err(status) => done(status),
            };
        }
        let waiter = self.waiter(sqid, command.cid, false);
        let status = match command.opcode {
            0x01 | 0x02 => self.read_write(command),
            0x08 => self.write_zeroes(command),
            _ => self.dataset_management(command),
        };
        if status == status::SUCCESS
            && matches!(command.opcode, 0x01 | 0x08)
            && (command.fua() || !self.features.write_cache)
        {
            return self.sync(waiter);
        }
        done(status)
    }

    /// A command of the NVM set on namespace 2 or 3. Its writes are durable
    /// at once, as far as these namespaces are, so a flush has nothing to do.
    /// What is deallocated reads as zeros: macOS deallocates in the panic log
    /// once it has read it, and must not find the same panic again.
    fn m1_store_io(&mut self, command: &Command) -> u16 {
        let slba = u64::from(command.cdw[0]) | u64::from(command.cdw[1]) << 32;
        let count = u64::from(command.cdw[2] & 0xffff) + 1;
        let len = count * m1_store::BLOCK as u64;
        let Some(mut store) = self.m1_store.take() else {
            return status::INVALID_NAMESPACE;
        };
        let result = match command.opcode {
            0x01 | 0x02 if len > 4096 << self.mdts => Err(status::INVALID_FIELD),
            0x01 => {
                let mut data = vec![0; len as usize];
                self.read_data(command, &mut data)
                    .and_then(|()| store.write(command.nsid, slba, &data))
            }
            0x02 => store
                .read(command.nsid, slba, count)
                .and_then(|data| self.write_data(command, &data)),
            0x08 => store.zero(command.nsid, slba, count),
            0x09 if command.cdw[1] & 4 != 0 => {
                let mut ranges = vec![0; ((command.cdw[0] & 0xff) as usize + 1) * 16];
                self.read_data(command, &mut ranges).and_then(|()| {
                    ranges.as_chunks::<16>().0.iter().try_for_each(|range| {
                        let count = u64::from(le32(&range[4..]));
                        store.zero(command.nsid, le64(&range[8..]), count)
                    })
                })
            }
            // A flush, and the hints of dataset management.
            _ => Ok(()),
        };
        self.m1_store = Some(store);
        result.err().unwrap_or(status::SUCCESS)
    }

    /// The start and the count of the blocks of a command, checked against
    /// the namespace.
    fn range(&self, command: &Command) -> Result<(u64, u64), u16> {
        let slba = u64::from(command.cdw[0]) | u64::from(command.cdw[1]) << 32;
        let count = u64::from(command.cdw[2] & 0xffff) + 1;
        match slba.checked_add(count) {
            Some(end) if end <= self.blocks() => Ok((slba, count)),
            _ => Err(status::LBA_RANGE),
        }
    }

    /// Give a write or a write of zeroes to the write thread. It completes
    /// later.
    fn start_write(&mut self, sqid: usize, command: &Command) -> Result<(), u16> {
        let write = command.opcode == 0x01;
        let count = u64::from(command.cdw[2] & 0xffff) + 1;
        if write && count * self.block() > 4096 << self.mdts {
            return Err(status::INVALID_FIELD);
        }
        let (slba, count) = self.range(command)?;
        if self.disk.read_only() {
            return Err(status::WRITE_PROTECTED);
        }
        let len = count * self.block();
        let data = if write {
            let mut data = vec![0; len as usize];
            self.read_data(command, &mut data)?;
            WriteData::Bytes(data)
        } else {
            WriteData::Zeroes(len)
        };
        let waiter = self.waiter(sqid, command.cid, false);
        if let Some(writes) = &self.writes {
            writes.start(WriteJob {
                waiter,
                fua: command.fua(),
                offset: slba * self.block(),
                data,
                blocks: write.then_some(count),
            });
        }
        Ok(())
    }

    fn read_write(&mut self, command: &Command) -> u16 {
        let write = command.opcode == 0x01;
        let count = u64::from(command.cdw[2] & 0xffff) + 1;
        if count * self.block() > 4096 << self.mdts {
            return status::INVALID_FIELD;
        }
        let (slba, count) = match self.range(command) {
            Ok(range) => range,
            Err(status) => return status,
        };
        if write && self.disk.read_only() {
            return status::WRITE_PROTECTED;
        }
        let mut data = vec![0; (count * self.block()) as usize];
        let result = if write {
            self.read_data(command, &mut data).and_then(|()| {
                self.disk
                    .write_at(slba * self.block(), &data)
                    .map_err(|_| status::INTERNAL)
            })
        } else {
            self.disk
                .read_at(slba * self.block(), &mut data)
                .map_err(|_| status::INTERNAL)
                .and_then(|()| self.write_data(command, &data))
        };
        if let Err(status) = result {
            return status;
        }
        let c = &mut self.counters;
        if write {
            c.writes += 1;
            c.blocks_written += count;
        } else {
            c.reads += 1;
            c.blocks_read += count;
        }
        status::SUCCESS
    }

    fn write_zeroes(&mut self, command: &Command) -> u16 {
        let (slba, count) = match self.range(command) {
            Ok(range) => range,
            Err(status) => return status,
        };
        if self.disk.read_only() {
            return status::WRITE_PROTECTED;
        }
        let block = self.block();
        match self.disk.write_zeroes_at(slba * block, count * block) {
            Ok(()) => status::SUCCESS,
            Err(_) => status::INTERNAL,
        }
    }

    fn dataset_management(&mut self, command: &Command) -> u16 {
        let ranges = (command.cdw[0] & 0xff) as usize + 1;
        let mut data = vec![0; ranges * 16];
        if let Err(status) = self.read_data(command, &mut data) {
            return status;
        }
        // Only deallocation does anything, and it is a hint: DLFEAT says
        // nothing of what a deallocated block reads.
        if command.cdw[1] & 4 == 0 {
            return status::SUCCESS;
        }
        if self.disk.read_only() {
            return status::WRITE_PROTECTED;
        }
        for range in data.as_chunks::<16>().0 {
            let count = u64::from(le32(&range[4..]));
            let slba = le64(&range[8..]);
            if slba
                .checked_add(count)
                .is_none_or(|end| end > self.blocks())
            {
                return status::LBA_RANGE;
            }
            if count != 0
                && self
                    .disk
                    .discard(slba * self.block(), count * self.block())
                    .is_err()
            {
                return status::INTERNAL;
            }
        }
        status::SUCCESS
    }

    // ---- BAR0 ----------------------------------------------------------

    fn bar0_read(&self, offset: u64, data: &mut [u8]) {
        data.fill(0);
        if (MSIX_TABLE..MSIX_TABLE + 16 * VECTORS as u64).contains(&offset) {
            let index = ((offset - MSIX_TABLE) / 4) as usize;
            let mut bytes = Vec::with_capacity(8);
            for i in 0..2 {
                let (vector, word) = ((index + i) / 4, (index + i) % 4);
                let value = self.table.get(vector).map_or(0, |entry| entry[word]);
                bytes.extend(value.to_le_bytes());
            }
            let start = (offset % 4) as usize;
            let len = data.len().min(bytes.len() - start);
            data[..len].copy_from_slice(&bytes[start..start + len]);
        } else if (MSIX_PBA..MSIX_PBA + 0x18).contains(&offset) {
            let mut bits = [0u8; 0x18];
            for (vector, pending) in self.pending.iter().enumerate() {
                if *pending {
                    bits[vector / 8] |= 1 << (vector % 8);
                }
            }
            let start = (offset - MSIX_PBA) as usize;
            let len = data.len().min(bits.len() - start);
            data[..len].copy_from_slice(&bits[start..start + len]);
        } else if offset < 0x1000 {
            self.register_read(offset, data);
        }
    }

    fn bar0_write(&mut self, offset: u64, data: &[u8]) {
        if (MSIX_TABLE..MSIX_TABLE + 16 * VECTORS as u64).contains(&offset) {
            if !offset.is_multiple_of(4) {
                return;
            }
            for (i, chunk) in data.chunks(4).enumerate() {
                let index = ((offset - MSIX_TABLE) / 4) as usize + i;
                let (vector, word) = (index / 4, index % 4);
                if vector >= VECTORS {
                    break;
                }
                let mut value = self.table[vector][word].to_le_bytes();
                value[..chunk.len()].copy_from_slice(chunk);
                let value = u32::from_le_bytes(value);
                self.table[vector][word] = if word == 3 { value & 1 } else { value };
                if word == 3 {
                    self.deliver(vector);
                }
            }
        } else if (MSIX_PBA..MSIX_PBA + 0x18).contains(&offset) {
            // The PBA is read-only.
        } else {
            self.register_write(offset, data);
        }
    }

    // ---- configuration space -------------------------------------------

    fn write_config_byte(&mut self, address: usize, byte: u8) {
        match address {
            0x04 => self.config[4] = byte & 0x07,
            0x05 => self.config[5] = byte & 0x05,
            0x0c | 0x3c => self.config[address] = byte,
            a if a == CAP_MSIX + 3 => self.config[a] = byte & 0xc0,
            a if a == CAP_PM + 4 => self.config[a] = (byte & 0x03) | 0x08,
            a if a == CAP_PCIE + 8 => self.config[a] = byte & 0x0f,
            a if a == CAP_PCIE + 0x29 => self.config[a] = byte & 0x80,
            _ => {}
        }
    }

    /// ANS saves the controller in JSON and appends the sparse blocks raw.
    pub(crate) fn save_parts(&self) -> (Vec<u8>, Option<&M1Store>) {
        let mut s = b"NVM1".to_vec();
        s.extend(self.config);
        let intms = self.cqs.lock().mask;
        for value in [intms, self.cc, self.csts, self.aqa, self.events] {
            s.extend(value.to_le_bytes());
        }
        s.extend(self.asq.to_le_bytes());
        s.extend(self.acq.to_le_bytes());
        s.extend(self.disk.size().to_le_bytes());
        for (sq, cq) in self.sqs.iter().zip(&self.cqs.lock().queues) {
            match sq {
                Some(sq) => {
                    s.push(1);
                    s.extend(sq.base.to_le_bytes());
                    for value in [sq.size, sq.head, sq.tail, u32::from(sq.cqid)] {
                        s.extend(value.to_le_bytes());
                    }
                }
                None => s.extend([0; 25]),
            }
            match cq {
                Some(cq) => {
                    s.push(1);
                    s.extend(cq.base.to_le_bytes());
                    for value in [cq.size, cq.head, cq.tail, u32::from(cq.vector)] {
                        s.extend(value.to_le_bytes());
                    }
                    s.push(u8::from(cq.phase) | u8::from(cq.interrupts) << 1);
                }
                None => s.extend([0; 26]),
            }
        }
        for (entry, pending) in self.table.iter().zip(&self.pending) {
            for word in entry {
                s.extend(word.to_le_bytes());
            }
            s.push(u8::from(*pending));
        }
        let f = self.features;
        for value in [
            f.arbitration,
            u32::from(f.temperature_over),
            u32::from(f.temperature_under),
            f.error_recovery,
            u32::from(f.write_cache),
            f.coalescing,
            f.write_atomicity,
            f.async_events,
        ] {
            s.extend(value.to_le_bytes());
        }
        let c = self.counters;
        for value in [c.blocks_read, c.blocks_written, c.reads, c.writes] {
            s.extend(value.to_le_bytes());
        }
        (s, self.m1_store.as_ref())
    }

    pub(crate) fn restore_parts(
        &mut self,
        state: &[u8],
        blocks: Option<&[u8]>,
    ) -> Result<(), DeviceError> {
        let invalid = || DeviceError::State("NVMe snapshot version or disk mismatch".into());
        let queues = (IO_QUEUES + 1) * (25 + 26);
        let length = 4 + 256 + 20 + 24 + queues + VECTORS * 17 + 32 + 32;
        if state.len() < length || &state[..4] != b"NVM1" {
            return Err(invalid());
        }
        // Namespaces 2 and 3 of the M1 are what comes after. A state from
        // before card #3104 ends here, as one does where nobody wrote them.
        let (state, inline) = state.split_at(length);
        let store = match blocks {
            Some(raw) if inline.is_empty() && !raw.is_empty() => raw,
            Some(_) => return Err(invalid()),
            None => inline,
        };
        let store = match &self.m1_store {
            Some(_) => Some(M1Store::load(store).ok_or_else(invalid)?),
            None if store.is_empty() => None,
            None => return Err(invalid()),
        };
        let mut at = 4;
        let mut take = |n: usize| {
            let bytes = &state[at..at + n];
            at += n;
            bytes
        };
        let config: [u8; 256] = take(256).try_into().unwrap();
        let words: Vec<u32> = (0..5).map(|_| le32(take(4))).collect();
        let asq = le64(take(8));
        let acq = le64(take(8));
        if le64(take(8)) != self.disk.size() || config[..4] != self.config[..4] {
            return Err(invalid());
        }
        let mut sqs = [None; IO_QUEUES + 1];
        let mut cqs = [None; IO_QUEUES + 1];
        for qid in 0..=IO_QUEUES {
            let sq = take(25);
            if sq[0] == 1 {
                sqs[qid] = Some(Sq {
                    base: le64(&sq[1..]),
                    size: le32(&sq[9..]),
                    head: le32(&sq[13..]),
                    tail: le32(&sq[17..]),
                    cqid: le32(&sq[21..]) as u16,
                });
            }
            let cq = take(26);
            if cq[0] == 1 {
                cqs[qid] = Some(Cq {
                    base: le64(&cq[1..]),
                    size: le32(&cq[9..]),
                    head: le32(&cq[13..]),
                    tail: le32(&cq[17..]),
                    vector: le32(&cq[21..]) as u16,
                    phase: cq[25] & 1 != 0,
                    interrupts: cq[25] & 2 != 0,
                });
            }
        }
        let valid_sq = |sq: &Sq| {
            (2..=MAX_ENTRIES).contains(&sq.size)
                && sq.head < sq.size
                && sq.tail < sq.size
                && usize::from(sq.cqid) <= IO_QUEUES
                && cqs[usize::from(sq.cqid)].is_some()
        };
        let valid_cq = |cq: &Cq| {
            (2..=MAX_ENTRIES).contains(&cq.size)
                && cq.head < cq.size
                && cq.tail < cq.size
                && usize::from(cq.vector) < VECTORS
        };
        if !sqs.iter().flatten().all(valid_sq) || !cqs.iter().flatten().all(valid_cq) {
            return Err(invalid());
        }
        let mut table = [[0; 4]; VECTORS];
        let mut pending = [false; VECTORS];
        for vector in 0..VECTORS {
            let entry = take(17);
            table[vector] = std::array::from_fn(|i| le32(&entry[4 * i..]));
            pending[vector] = entry[16] != 0;
        }
        let f: Vec<u32> = (0..8).map(|_| le32(take(4))).collect();
        let c: Vec<u64> = (0..4).map(|_| le64(take(8))).collect();
        // A saved state holds no flush in flight (its owner waited for the
        // sync before the save, and restores one whose completion waits),
        // and one in flight here is abandoned.
        self.flushing = None;
        self.to_sync.clear();
        self.m1_store = store;
        self.config = config;
        [self.cc, self.csts, self.aqa, self.events] =
            [words[1], words[2], words[3], words[4].min(AER_LIMIT)];
        self.asq = asq;
        self.acq = acq;
        self.sqs = sqs;
        {
            let mut shared = self.cqs.lock();
            shared.queues = cqs;
            shared.mask = words[0];
            if let Some(recorder) = &shared.recorder {
                recorder.forget();
            }
        }
        self.table = table;
        self.pending = pending;
        self.features = Features {
            arbitration: f[0],
            temperature_over: f[1] as u16,
            temperature_under: f[2] as u16,
            error_recovery: f[3],
            write_cache: f[4] != 0,
            coalescing: f[5],
            write_atomicity: f[6],
            async_events: f[7],
        };
        self.counters = Counters {
            blocks_read: c[0],
            blocks_written: c[1],
            reads: c[2],
            writes: c[3],
        };
        self.update_interrupts();
        Ok(())
    }

    /// The namespace's image, for the machine's snapshot of its disks.
    pub fn with_disk<R>(&mut self, f: impl FnOnce(&mut dyn DiskImage) -> R) -> R {
        f(self.disk.as_mut())
    }
}

impl PciDevice for Nvme {
    fn config_read(&mut self, reg: usize) -> u32 {
        if reg >= 64 {
            return 0;
        }
        le32(&self.config[reg * 4..])
    }

    fn config_write(&mut self, reg: usize, offset: u64, data: &[u8]) {
        let was_enabled = self.msix_enabled();
        let was_masked = self.msix_control() & 0x4000 != 0;
        for (i, byte) in data.iter().enumerate() {
            let address = reg * 4 + offset as usize + i;
            if address < 256 {
                self.write_config_byte(address, *byte);
            }
        }
        let masked = self.msix_control() & 0x4000 != 0;
        if self.msix_enabled() && (!was_enabled || (was_masked && !masked)) {
            self.deliver_all();
        }
        self.update_interrupts();
    }

    fn bars(&self) -> Vec<BarInfo> {
        vec![BarInfo {
            index: 0,
            size: BAR_SIZE,
            kind: BarKind::Mmio64 {
                prefetchable: false,
            },
        }]
    }

    fn bar_read(&mut self, bar: u8, offset: u64, data: &mut [u8]) {
        if bar == 0 && offset < BAR_SIZE {
            self.bar0_read(offset, data);
        } else {
            data.fill(0);
        }
    }

    fn bar_write(&mut self, bar: u8, offset: u64, data: &[u8]) {
        if bar == 0 && offset < BAR_SIZE {
            self.bar0_write(offset, data);
        }
    }
}

impl Snapshot for Nvme {
    fn state_id(&self) -> String {
        self.id.clone()
    }
    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        let (mut state, store) = self.save_parts();
        if let Some(store) = store {
            store.save_into(&mut state);
        }
        Ok(state)
    }
    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        self.restore_parts(state, None)
    }
}

impl Resettable for Nvme {
    fn reset(&mut self) -> Result<(), DeviceError> {
        if self.sync_errors.lost() {
            log::warn!(
                "{}: the machine resets after a failed sync of the disk image: writes from before the reset may be missing from the disk, and the next flush fails",
                self.id
            );
        }
        self.power_on();
        Ok(())
    }
}

impl PciSnapshot for Nvme {
    fn snapshot_id(&self) -> String {
        self.state_id()
    }
    fn save_function_state(&self) -> Result<Vec<u8>, DeviceError> {
        self.save_state()
    }
    fn save_wrapped_state(&self) -> Result<Vec<u8>, DeviceError> {
        Ok(Vec::new())
    }
    fn restore_function_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        self.restore_state(state)
    }
    fn restore_wrapped_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        if state.is_empty() {
            Ok(())
        } else {
            Err(DeviceError::State("unexpected NVMe wrapped state".into()))
        }
    }
}
