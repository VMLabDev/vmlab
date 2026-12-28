//! The NVMe controller of the Apple M1, ANS2 (phase asahi K5, the Apple
//! front of N12, card Z11): `nvme@27bcc0000` of `t8103.dtsi`, compatible
//! `apple,t8103-nvme-ans2` and `apple,nvme-ans2`, with its coprocessor's
//! ASC and mailbox (`reg-names` `ans`, and `mbox@277408000`) and its SART
//! (`sart.rs`).
//!
//! Sources: W4, Linux's `drivers/nvme/host/apple.c` (the registers below,
//! the boot of the coprocessor through RTKit and the boot status it waits
//! for, one admin and one I/O queue of 64 entries that share their tags,
//! linear submission by the tag, the TCBs of the NVMMU: 128 bytes, the
//! opcode at 0, the PRPs at 0x18 and 0x20, filled before the doorbell and
//! invalidated after the completion; the chicken bit 11 of 0x24008; the
//! buffers of RTKit allowed through SART; the one interrupt), and the nodes
//! of `t8103.dtsi`; W6, U-Boot's `drivers/nvme/nvme_apple.c` (the same
//! registers, `ANS_MODESEL` at 0x1304, a TCB array per queue indexed by
//! the slot, written before the controller is enabled). Read for facts,
//! nothing copied. The NVMe part is the core of card Z10 (`nvme/mod.rs`).
//!
//! What the model does:
//!
//! - **The coprocessor** is an [`Asc`] whose RTKit has the three service
//!   endpoints and one application endpoint, [`ENDPOINT`] (phase macos-m1
//!   MC12c, stop S4), with no function: the kernel of macOS publishes a
//!   service for each endpoint of the map, and Apple's NVMe driver waits
//!   for the service of the first application endpoint before it touches
//!   the NVMe block. Linux starts the three service endpoints only, and a
//!   message to the endpoint would be echoed, as on the test coprocessor
//!   (mark TR: the boot of 13.5 sends it none). It writes its system log into
//!   the buffer the AP gave it only where the SART allows the range: no
//!   other DMA of the coprocessor's own exists in the model.
//! - **The boot status** (0x1300) reads `0xde71ce55` while RTKit is on
//!   (the IOP power state `ON`), and 0 otherwise.
//! - **The controller** is the NVMe core with namespace 1 on the disk and
//!   the two small ones of the M1 as 2 and 3 ([`crate::nvme::m1_store`],
//!   card #3104). Identify controller counts [`NAMESPACES`], MDTS is [`MDTS`] (card #2927), and
//!   the vendor commands of Apple's driver complete and do nothing
//!   ([`Nvme::with_apple_vendor_commands`]; card #2782, stop S5).
//!   It enables only while the coprocessor is on: a write of CC.EN before
//!   is dropped, and CSTS.RDY stays clear (mark D). A stop of the
//!   coprocessor's CPU disables it (mark D).
//! - **Linear submission** (0x24908 bit 0): a write of a tag to the admin
//!   (0x2490c) or the I/O (0x24910) doorbell runs the entry at that tag of
//!   the queue, with the opcode and the PRPs of the TCB at that tag of the
//!   queue's TCB array (0x28108, 0x28110). A TCB array at 0 is refused by
//!   the NVMMU ([`Nvme::linear_submit`]). `NUM_TCBS` (0x28100) is kept and
//!   read back and bounds no tag: Apple's driver writes 63 there, makes an
//!   I/O queue of 257 entries and submits tags above 63 on it (card #2782,
//!   stop S8, seen on our model), so the bound that the model had there
//!   was not the machine's. A tag is bounded by the size of its queue.
//!   The TCB's opcode is not compared with the command's: m1n1's driver
//!   writes 0 there for every command (W2 `src/nvme.c`, card Z16), and runs
//!   on the M1. While the chicken bit 11 of 0x24008 is set,
//!   a TCB with a PRP of zero is refused; it is clear at power-on (card
//!   Z16: m1n1's driver never clears it and sends commands with a PRP of
//!   zero; Linux and U-Boot clear it, mark D for the check itself).
//!   A tag whose completion queue is full waits and runs when the host
//!   consumes an entry. The ring doorbells of the standard queues do
//!   nothing; ANS2 without linear queues (the T8015's) is not built.
//! - **CoastGuard** (0x13c8 bit 0, card #3260, stop G1511; the name is the
//!   driver's own): a kernel under the page table monitor writes 1 there,
//!   never touches 0x24908, and uses the linear doorbells. So the bit turns
//!   the linear queues on as 0x24908 does (mark TR). No open text names it,
//!   and the model does nothing else for it.
//! - **The NVMMU's invalidation** (0x28118) is stored and its status
//!   (0x28120) reads 0: the model reads a TCB at the doorbell and keeps no
//!   copy (mark D).
//! - **Identify controller** names Apple's PCI vendor, a model of
//!   vmlab-hv's own and the disk's id as the serial number, and offers no
//!   asynchronous event notice: Linux's driver has no way to submit an
//!   asynchronous event request, and its core asks for one for each
//!   notice that OAES offers (card Z11's finding F3).
//! - **The interrupt** is the core's INTx: a level while a completion queue
//!   holds entries the host has not consumed.
//! - **A flush** behind [`AnsNvme`] syncs the image on a thread of its own
//!   (card #2865, `Nvme::set_flush_wake`): the reads of the I/O queue
//!   go on meanwhile, and so do the writes on an image with a writer (a raw
//!   one). Every other I/O command waits for it in order, and
//!   its completion is posted when the sync returned. On helios a sync of
//!   the disk took up to 20 s under the host's other load, and the boot of
//!   macOS waited for its reads behind it with every vCPU idle while the
//!   guest's clock ran on, into the 60 s busy timeout of its registry.
//! - **A write** to an image with a writer runs on a thread of its own too
//!   (card #2996): the host held a write for up to 2.3 s, and the reads behind
//!   it on the worker waited as long.
//! - **A write with FUA**, and every write while the guest has the volatile
//!   write cache off, completes after a sync that began after its data was
//!   written. Those that wait together share one sync.
//! - **The recorder** ([`recorder`], cards #2927 and #3047) names a command
//!   that is open for 20 s in the log, and more when the environment asks
//!   for it.
//! - Every other word of the NVMe block is stored (0x1210 and 0x1304
//!   among them). [`AnsNvme`] serves such a word without waiting for the
//!   commands before it (card #3655): macOS 27 uses 0x28000 to 0x2801c while
//!   it reads and writes the disk, and the wait for the host's disk there
//!   kept the doorbells of the other CPUs waiting too.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;

use parking_lot::Mutex;
use vm_memory::{Bytes, GuestAddress};
use vmlab_disk::DiskImage;

use crate::apple::asc::Asc;
use crate::apple::rtkit::{Dma, Phase, Rtkit};
use crate::apple::sart::Sart;
use crate::nvme::{Advance, CommandRecorder, CompletionQueues, Ended, Linear, Nvme, Tcb};
use crate::{
    BusDevice, DeviceError, GuestMemory, IrqLine, MsiMessage, MsiSink, Resettable, Snapshot,
};

pub mod recorder;

use recorder::Recorder;

/// The size of the NVMe block (`reg` "nvme").
pub const NVME_SIZE: u64 = 0x4_0000;

pub const MAX_PEND_CMDS_CTRL: u64 = 0x1210;
pub const BOOT_STATUS: u64 = 0x1300;
pub const BOOT_STATUS_OK: u32 = 0xde71_ce55;
pub const MODESEL: u64 = 0x1304;
pub const UNKNOWN_CTRL: u64 = 0x2_4008;
pub const PRP_NULL_CHECK: u32 = 1 << 11;
pub const LINEAR_SQ_CTRL: u64 = 0x2_4908;
pub const LINEAR_SQ_EN: u32 = 1;
/// The switch that the driver of macOS 27 writes in place of
/// [`LINEAR_SQ_CTRL`], bit 0 (card #3260, stop G1511).
pub const COAST_GUARD: u64 = 0x13c8;
pub const COAST_GUARD_EN: u32 = 1;
pub const LINEAR_ASQ_DB: u64 = 0x2_490c;
pub const LINEAR_IOSQ_DB: u64 = 0x2_4910;
/// The core's interrupt mask registers, set and clear.
const INTMS: u64 = 0x0c;
const INTMC: u64 = 0x10;
const ADMIN_CQ_HEAD: u64 = 0x1004;
const IO_CQ_HEAD: u64 = 0x100c;
pub const NVMMU_NUM_TCBS: u64 = 0x2_8100;
pub const NVMMU_ASQ_TCB_BASE: u64 = 0x2_8108;
pub const NVMMU_IOSQ_TCB_BASE: u64 = 0x2_8110;
pub const NVMMU_TCB_INVAL: u64 = 0x2_8118;
pub const NVMMU_TCB_STAT: u64 = 0x2_8120;
/// The size of a TCB, and the offsets of its fields.
pub const TCB_SIZE: u64 = 0x80;
pub const TCB_PRP1: u64 = 0x18;
pub const TCB_PRP2: u64 = 0x20;
/// The controller's registers and doorbells, below this offset, are the
/// core's.
const CORE_END: u64 = 0x1100;

/// The PCI vendor of Apple and the model number of identify controller:
/// vmlab-hv's own model (mark D, no Apple data).
pub const VENDOR: u16 = 0x106b;
pub const MODEL: &str = "vmlab-hv ANS2";
/// NN of identify controller (card #2782, stop S5). Apple's driver takes
/// the 256 of the NVMe core as none. 3 is ours: the count that the boot
/// was run with, and Linux and m1n1 use namespace 1 whatever the count.
pub const NAMESPACES: u32 = 3;

/// MDTS of identify controller: 2^8 pages of 4 KiB, so 1 MiB a command
/// (card #2927). Public reports of smartctl on the M1's own SSD (the models
/// AP0256Q and AP0512Q) name a "Maximum Data Transfer Size" of 256 pages.
/// The driver of macOS sends commands above the 512 KiB of the NVMe core's
/// QEMU model, and the controller refused them with Invalid Field: the
/// guest lost those writes.
pub const MDTS: u8 = 8;

/// The application endpoint of the coprocessor's endpoint map (MC12c, stop
/// S4): the first number that RTKit gives an application (T2, m1n1's
/// `proxyclient/m1n1/fw/asc`, where the endpoints of a service end at 0x1f).
pub const ENDPOINT: u8 = 0x20;

/// What the system log calls the coprocessor.
pub const LABEL: &str = "the NVMe coprocessor";

/// The Apple registers of the NVMe block.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Registers {
    unknown_ctrl: u32,
    linear_sq_ctrl: u32,
    num_tcbs: u32,
    tcb_base: [u64; 2],
    tcb_inval: u32,
    /// Every other word that was written, in a snapshot. The words of a
    /// running ANS2 are in [`Ans::words`].
    words: BTreeMap<u64, u32>,
}

/// The words of the NVMe block that are stored and do nothing.
type Words = Arc<Mutex<BTreeMap<u64, u32>>>;

/// Whether the word at `offset` is stored and does nothing else.
fn plain(offset: u64) -> bool {
    offset >= CORE_END
        && !matches!(
            offset,
            COAST_GUARD
                | BOOT_STATUS
                | UNKNOWN_CTRL
                | LINEAR_SQ_CTRL
                | LINEAR_ASQ_DB
                | LINEAR_IOSQ_DB
                | NVMMU_NUM_TCBS..=NVMMU_TCB_STAT
        )
}

/// Whether an access of `len` bytes at `offset` is one or two whole words
/// that are all [`plain`].
fn plain_access(offset: u64, len: usize) -> bool {
    match len {
        4 => offset.is_multiple_of(4) && plain(offset),
        8 => offset.is_multiple_of(8) && plain(offset) && plain(offset + 4),
        _ => false,
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct State {
    asc: Vec<u8>,
    nvme: Vec<u8>,
    registers: Registers,
    held: VecDeque<(u8, u32)>,
    /// A state from before card #2865 has none.
    #[serde(default)]
    after_flush: VecDeque<(u8, u32)>,
    /// A state from before card #2959 has none: the slot of such a flush is
    /// in `held`, and the flush runs again.
    /// A state from before card #2996 has at most one flush here, and a new
    /// one has everything in `ended`.
    #[serde(default, skip_serializing)]
    ended_flush: Option<Ended>,
    #[serde(default)]
    ended: VecDeque<Ended>,
    /// A state from before card #2996 has none.
    #[serde(default)]
    sync_lost: bool,
}

/// The ANS2 has one interrupt and no MSI.
struct NoMsi;

impl MsiSink for NoMsi {
    fn signal(&self, _: MsiMessage) {}
}

/// The ANS2: its coprocessor and its NVMe controller.
pub struct Ans {
    asc: Asc,
    nvme: Nvme,
    memory: GuestMemory,
    registers: Registers,
    /// Shared with [`AnsNvme`], which serves the plain ones.
    words: Words,
    /// The slots whose completion queue was full, by queue, in order.
    held: VecDeque<(u8, u32)>,
    /// The slots that wait for the flush in flight to end, in order
    /// ([`Linear::Wait`]).
    after_flush: VecDeque<(u8, u32)>,
    /// Posted doorbells from before an out-of-band reset are obsolete.
    generation: Arc<AtomicU64>,
    recorder: Option<Arc<Recorder>>,
    id: String,
}

impl Ans {
    /// An ANS2 whose namespace is `disk`, reporting the serial number
    /// `serial`, with its interrupt on `irq`, its coprocessor's DMA allowed
    /// by `sart`, and the key `id` for its snapshot section.
    pub fn new(
        id: impl Into<String>,
        memory: GuestMemory,
        irq: Arc<dyn IrqLine>,
        disk: Box<dyn DiskImage>,
        serial: &str,
        sart: Arc<Mutex<Sart>>,
    ) -> Result<Self, DeviceError> {
        let id = id.into();
        let dma: Dma = {
            let memory = memory.clone();
            Arc::new(move |address, bytes: &[u8]| {
                if !sart.lock().allows(address, bytes.len() as u64) {
                    log::warn!(
                        "apple/ans: the coprocessor's DMA of {} bytes at {address:#x} is \
                         outside the SART",
                        bytes.len()
                    );
                    return false;
                }
                memory.write_slice(bytes, GuestAddress(address)).is_ok()
            })
        };
        let rtkit = Rtkit::new(format!("{id}/rtkit"), &[ENDPOINT], dma).labelled(LABEL);
        let nvme = Nvme::new(
            format!("{id}/nvme"),
            memory.clone(),
            irq,
            Arc::new(NoMsi),
            disk,
            serial,
        )?
        .with_identity(VENDOR, MODEL)
        .without_event_notices()
        .with_namespace_count(NAMESPACES)
        .with_m1_store()
        .with_apple_vendor_commands()
        .with_mdts(MDTS)
        .with_4k_blocks()?;
        Ok(Self {
            asc: Asc::new(format!("{id}/asc"), rtkit),
            nvme,
            memory,
            registers: Registers::default(),
            words: Words::default(),
            held: VecDeque::new(),
            after_flush: VecDeque::new(),
            generation: Arc::new(AtomicU64::new(0)),
            recorder: None,
            id,
        })
    }

    /// The same ANS2 with the conversation that a kernel under the monitors
    /// takes ([`Asc::under_monitors`], card #3258).
    pub fn under_monitors(mut self, monitored: bool) -> Self {
        self.asc = self.asc.under_monitors(monitored);
        self
    }

    /// The same ANS2 with each command noted in `recorder` (card #2927).
    pub fn with_recorder(mut self, recorder: Option<Arc<Recorder>>) -> Self {
        self.nvme
            .set_recorder(recorder.clone().map(|r| r as Arc<dyn CommandRecorder>));
        self.recorder = recorder;
        self
    }

    /// The same ANS2 with `entries` as its CAP.MQES, where the tree says a
    /// number (card #3260, stop G1510). The page table monitor of macOS 27
    /// refuses a driver whose number is another than the tree's, and the
    /// driver takes CAP.MQES as it is, without the 1 that NVMe adds (a trace:
    /// 63 for an MQES of 63, and 256, its own most, for 2047). A queue then has
    /// one entry more than the number, as the 257 of stop S8.
    pub fn with_queue_entries(mut self, entries: Option<u32>) -> Self {
        if let Some(entries) = entries {
            self.nvme.set_mqes(entries);
        }
        self
    }

    /// The same ANS2 with the types of its namespaces, each a number of a
    /// namespace and its type (card #3104,
    /// [`crate::nvme::m1_store::TYPE`]).
    pub fn with_namespace_types(mut self, types: Vec<(u32, u32)>) -> Self {
        self.nvme.set_namespace_types(types);
        self
    }

    /// The coprocessor's ASC, for the machine's interrupts.
    pub fn asc(&mut self) -> &mut Asc {
        &mut self.asc
    }

    /// Whether RTKit is on.
    pub fn booted(&self) -> bool {
        self.asc.rtkit().phase() == Phase::Running
    }

    /// The namespace's image.
    pub fn with_disk<R>(&mut self, f: impl FnOnce(&mut dyn DiskImage) -> R) -> R {
        self.nvme.with_disk(f)
    }

    /// A read of the ASC block (the ASC's registers, then its mailbox at
    /// +0x8000).
    pub fn asc_read(&mut self, offset: u64, data: &mut [u8]) {
        self.asc.read(offset, data);
    }

    /// A write of the ASC block. A stop of the CPU disables the controller.
    pub fn asc_write(&mut self, offset: u64, data: &[u8]) {
        let was = self.asc.running();
        self.asc.write(offset, data);
        if was && !self.asc.running() && self.nvme.ready() {
            log::info!(
                "{}: the coprocessor stops: the controller is disabled",
                self.id
            );
            self.nvme.disable();
            self.held.clear();
            self.after_flush.clear();
            self.generation.fetch_add(1, Ordering::Release);
        }
    }

    /// Whether one of the two switches has the linear queues on.
    fn linear(&self) -> bool {
        let coast_guard = self.words.lock().get(&COAST_GUARD).copied().unwrap_or(0);
        self.registers.linear_sq_ctrl & LINEAR_SQ_EN != 0 || coast_guard & COAST_GUARD_EN != 0
    }

    fn register(&self, offset: u64) -> u32 {
        let r = &self.registers;
        match offset {
            BOOT_STATUS => {
                if self.booted() {
                    BOOT_STATUS_OK
                } else {
                    0
                }
            }
            UNKNOWN_CTRL => r.unknown_ctrl,
            LINEAR_SQ_CTRL => r.linear_sq_ctrl,
            NVMMU_NUM_TCBS => r.num_tcbs,
            NVMMU_ASQ_TCB_BASE => r.tcb_base[0] as u32,
            0x2_810c => (r.tcb_base[0] >> 32) as u32,
            NVMMU_IOSQ_TCB_BASE => r.tcb_base[1] as u32,
            0x2_8114 => (r.tcb_base[1] >> 32) as u32,
            NVMMU_TCB_INVAL => r.tcb_inval,
            NVMMU_TCB_STAT | LINEAR_ASQ_DB | LINEAR_IOSQ_DB => 0,
            _ => self.words.lock().get(&offset).copied().unwrap_or(0),
        }
    }

    fn set_register(&mut self, offset: u64, value: u32) {
        let half = |base: &mut u64, high: bool| {
            *base = if high {
                (*base & 0xffff_ffff) | u64::from(value) << 32
            } else {
                (*base & !0xffff_ffff) | u64::from(value)
            };
        };
        let r = &mut self.registers;
        match offset {
            BOOT_STATUS | NVMMU_TCB_STAT => {}
            UNKNOWN_CTRL => r.unknown_ctrl = value,
            LINEAR_SQ_CTRL => {
                r.linear_sq_ctrl = value;
                let linear = self.linear();
                self.nvme.set_linear(linear);
            }
            COAST_GUARD => {
                self.words.lock().insert(offset, value);
                let linear = self.linear();
                self.nvme.set_linear(linear);
            }
            LINEAR_ASQ_DB => self.submit(0, value),
            LINEAR_IOSQ_DB => self.submit(1, value),
            NVMMU_NUM_TCBS => r.num_tcbs = value,
            NVMMU_ASQ_TCB_BASE => half(&mut r.tcb_base[0], false),
            0x2_810c => half(&mut r.tcb_base[0], true),
            NVMMU_IOSQ_TCB_BASE => half(&mut r.tcb_base[1], false),
            0x2_8114 => half(&mut r.tcb_base[1], true),
            NVMMU_TCB_INVAL => r.tcb_inval = value,
            _ => {
                self.words.lock().insert(offset, value);
            }
        }
    }

    /// The TCB at `tag` of queue `qid`'s array, as the NVMMU reads it.
    fn tcb(&self, qid: usize, tag: u32) -> Option<Tcb> {
        let base = self.registers.tcb_base[qid];
        if base == 0 {
            return None;
        }
        let mut bytes = [0u8; TCB_SIZE as usize];
        self.memory
            .read_slice(&mut bytes, GuestAddress(base + u64::from(tag) * TCB_SIZE))
            .ok()?;
        let at = |offset: u64| {
            let offset = offset as usize;
            u64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap())
        };
        Some(Tcb {
            prp1: at(TCB_PRP1),
            prp2: at(TCB_PRP2),
        })
    }

    /// A tag written to the linear doorbell of queue `qid`.
    fn submit(&mut self, qid: usize, tag: u32) {
        if !self.linear() {
            log::warn!("{}: a linear doorbell while linear queues are off", self.id);
            if let Some(recorder) = &self.recorder {
                recorder.ignored(qid, tag);
            }
            return;
        }
        if !self.held.is_empty() {
            self.held.push_back((qid as u8, tag));
            return;
        }
        self.run(qid, tag);
    }

    /// Run a slot; `false` when its completion queue is full and it waits.
    /// A slot that waits for the flush in flight joins `after_flush`.
    fn run(&mut self, qid: usize, tag: u32) -> bool {
        match self.run_slot(qid, tag, false) {
            Linear::Done | Linear::Ignored => true,
            Linear::Full => {
                self.held.push_front((qid as u8, tag));
                false
            }
            Linear::Wait => {
                self.after_flush.push_back((qid as u8, tag));
                true
            }
        }
    }

    fn run_slot(&mut self, qid: usize, tag: u32, waited: bool) -> Linear {
        let tcb = self.tcb(qid, tag);
        let null_check = self.registers.unknown_ctrl & PRP_NULL_CHECK != 0;
        let outcome = self.nvme.linear_submit(qid, tag, tcb, null_check, waited);
        if outcome == Linear::Ignored {
            log::warn!("{}: tag {tag} of queue {qid} is no command", self.id);
            if let Some(recorder) = &self.recorder {
                recorder.ignored(qid, tag);
            }
        }
        outcome
    }

    /// Post the completions that waited for room, then run the
    /// slots that waited for it, in order.
    fn release(&mut self) {
        self.advance_flush(false);
        while let Some((qid, tag)) = self.held.pop_front() {
            if !self.run(usize::from(qid), tag) {
                return;
            }
        }
    }

    /// Take the flush in flight on once its sync returned, and when it
    /// completed, run the slots that waited for it, in order (card #2865).
    /// The first flush among them starts, the others share its sync, and
    /// what it holds back waits on (card #2996).
    pub fn flush_synced(&mut self) {
        self.advance_flush(false);
    }

    /// Wait for the flush in flight, for every flush that the slots behind
    /// it start, and for the writes in flight, as a snapshot and a drain
    /// need.
    pub fn finish_flush(&mut self) {
        loop {
            while self.advance_flush(true) {}
            self.nvme.finish_writes();
            // A write with FUA that just returned starts a sync.
            if !self.nvme.syncing() {
                return;
            }
        }
    }

    /// `true` when a flush ended. One that ends with its completion queue
    /// full keeps its status and waits for room (card #2959), and so do the
    /// slots behind it.
    fn advance_flush(&mut self, wait: bool) -> bool {
        match self.nvme.advance_flush(wait) {
            Advance::Pending => false,
            Advance::Done => {
                self.release_after_flush();
                true
            }
        }
    }

    fn release_after_flush(&mut self) {
        let mut waited = std::mem::take(&mut self.after_flush);
        while let Some((qid, tag)) = waited.pop_front() {
            match self.run_slot(usize::from(qid), tag, true) {
                Linear::Done | Linear::Ignored => {}
                Linear::Full => {
                    self.held.push_back((qid, tag));
                    self.held.extend(waited);
                    return;
                }
                Linear::Wait => self.after_flush.push_back((qid, tag)),
            }
        }
    }

    /// A read of the NVMe block.
    pub fn nvme_read(&mut self, offset: u64, data: &mut [u8]) {
        if offset < CORE_END {
            self.nvme.registers_read(offset, data);
            return;
        }
        let aligned = offset & !3;
        let mut bytes = self.register(aligned).to_le_bytes().to_vec();
        if data.len() == 8 && offset.is_multiple_of(8) {
            bytes.extend(self.register(aligned + 4).to_le_bytes());
        }
        let within = (offset - aligned) as usize;
        for (byte, value) in data
            .iter_mut()
            .zip(bytes[within..].iter().chain(std::iter::repeat(&0)))
        {
            *byte = *value;
        }
    }

    /// A write of the NVMe block.
    pub fn nvme_write(&mut self, offset: u64, data: &[u8]) {
        if offset < CORE_END {
            if offset == 0x14 && !self.nvme.ready() && !self.booted() {
                let mut value = [0; 4];
                for (value, byte) in value.iter_mut().zip(data) {
                    *value = *byte;
                }
                if u32::from_le_bytes(value) & 1 != 0 {
                    log::warn!(
                        "{}: CC.EN while the coprocessor is not on: dropped",
                        self.id
                    );
                    return;
                }
            }
            self.nvme.registers_write(offset, data);
            if offset >= 0x1000 {
                self.release();
            }
            if !self.nvme.ready() {
                self.held.clear();
                self.after_flush.clear();
            }
            return;
        }
        let mut value = [0; 8];
        for (value, byte) in value.iter_mut().zip(data) {
            *value = *byte;
        }
        let value = u64::from_le_bytes(value);
        let aligned = offset & !3;
        self.set_register(aligned, value as u32);
        if data.len() == 8 && offset.is_multiple_of(8) {
            self.set_register(aligned + 4, (value >> 32) as u32);
        }
    }
}

/// The ASC block of an ANS2 on the bus.
pub struct AnsAsc(pub Arc<Mutex<Ans>>);

impl BusDevice for AnsAsc {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        self.0.lock().asc_read(offset, data);
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        self.0.lock().asc_write(offset, data);
    }
}

enum NvmeWork {
    Write {
        generation: u64,
        offset: u64,
        data: [u8; 4],
        len: usize,
    },
    Release(u64),
    /// The sync of a flush or a write returned (cards #2865 and #2996).
    Synced,
    Drain(mpsc::SyncSender<()>),
    Stop,
}

/// The NVMe block of an ANS2 on the bus. Submit on the worker and
/// acknowledge completions on the vCPU without waiting for disk I/O.
pub struct AnsNvme {
    ans: Arc<Mutex<Ans>>,
    completions: Arc<Mutex<CompletionQueues>>,
    words: Words,
    recorder: Option<Arc<Recorder>>,
    generation: Arc<AtomicU64>,
    pending: mpsc::SyncSender<NvmeWork>,
    worker: Option<JoinHandle<()>>,
}

impl AnsNvme {
    pub fn new(ans: Arc<Mutex<Ans>>) -> Result<Self, DeviceError> {
        // Room for the 64 I/O tags, each with a submission, TCB
        // invalidation and completion acknowledgement, and admin traffic.
        let (pending, work) = mpsc::sync_channel(256);
        let (generation, completions, words, recorder) = {
            let mut ans = ans.lock();
            // The thread of a flush tells the worker that its sync
            // returned. It never waits for room: the worker takes every
            // flush on after each piece of work too.
            let synced = pending.clone();
            ans.nvme.set_flush_wake(Arc::new(move || {
                let _ = synced.try_send(NvmeWork::Synced);
            }));
            (
                ans.generation.clone(),
                ans.nvme.completion_queues(),
                ans.words.clone(),
                ans.recorder.clone(),
            )
        };
        let inner = ans.clone();
        let worker = std::thread::Builder::new()
            .name("apple-ans-nvme".into())
            .spawn(move || {
                while let Ok(work) = work.recv() {
                    match work {
                        NvmeWork::Write {
                            generation,
                            offset,
                            data,
                            len,
                        } => {
                            let mut ans = inner.lock();
                            if ans.generation.load(Ordering::Acquire) == generation {
                                ans.nvme_write(offset, &data[..len]);
                            }
                            ans.flush_synced();
                        }
                        NvmeWork::Synced => inner.lock().flush_synced(),
                        NvmeWork::Drain(done) => {
                            let _ = done.send(());
                        }
                        NvmeWork::Release(generation) => {
                            let mut ans = inner.lock();
                            if ans.generation.load(Ordering::Acquire) == generation {
                                ans.release();
                            }
                            ans.flush_synced();
                        }
                        NvmeWork::Stop => return,
                    }
                }
            })?;
        Ok(Self {
            ans,
            completions,
            words,
            recorder,
            generation,
            pending,
            worker: Some(worker),
        })
    }

    fn drain(&self) {
        let (done, drained) = mpsc::sync_channel(0);
        self.pending
            .send(NvmeWork::Drain(done))
            .expect("ANS2 worker is alive");
        drained.recv().expect("ANS2 worker drained its writes");
    }
}

impl BusDevice for AnsNvme {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        // The model completes TCB invalidations immediately. Linux reads
        // this status after each completion, still under its queue lock.
        if (offset & !3) == NVMMU_TCB_STAT && data.len() <= 4 {
            data.fill(0);
            return;
        }
        if plain_access(offset, data.len()) {
            let words = self.words.lock();
            for (at, word) in (offset..).step_by(4).zip(data.chunks_mut(4)) {
                word.copy_from_slice(&words.get(&at).copied().unwrap_or(0).to_le_bytes());
            }
            return;
        }
        self.drain();
        self.ans.lock().nvme_read(offset, data);
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        if matches!(offset, ADMIN_CQ_HEAD | IO_CQ_HEAD) {
            let generation = self.generation.load(Ordering::Acquire);
            let mut bytes = [0; 4];
            let len = data.len().min(bytes.len());
            bytes[..len].copy_from_slice(&data[..len]);
            let qid = usize::from(offset == IO_CQ_HEAD);
            let acknowledged = self
                .completions
                .lock()
                .acknowledge(qid, u32::from_le_bytes(bytes));
            if acknowledged {
                self.pending
                    .send(NvmeWork::Release(generation))
                    .expect("ANS2 worker is alive");
            }
            return;
        }
        // macOS writes these for its interrupts. Behind `drain` such a write
        // waited for the disk and kept the other CPUs' doorbells waiting:
        // up to 94 ms on helios, longer than a spinlock of the guest may be
        // held (card #2923).
        if matches!(offset, INTMS | INTMC)
            && let Ok(vectors) = <[u8; 4]>::try_from(data)
        {
            self.completions
                .lock()
                .set_mask(u32::from_le_bytes(vectors), offset == INTMS);
            return;
        }
        if matches!(offset, LINEAR_ASQ_DB | LINEAR_IOSQ_DB | NVMMU_TCB_INVAL) && data.len() <= 4 {
            let mut bytes = [0; 4];
            bytes[..data.len()].copy_from_slice(data);
            if let Some(recorder) = &self.recorder
                && offset != NVMMU_TCB_INVAL
            {
                recorder.submit(
                    usize::from(offset == LINEAR_IOSQ_DB),
                    u32::from_le_bytes(bytes),
                );
            }
            self.pending
                .send(NvmeWork::Write {
                    generation: self.generation.load(Ordering::Acquire),
                    offset,
                    data: bytes,
                    len: data.len(),
                })
                .expect("ANS2 worker is alive");
            return;
        }
        if plain_access(offset, data.len()) {
            let mut words = self.words.lock();
            for (at, word) in (offset..).step_by(4).zip(data.as_chunks::<4>().0) {
                words.insert(at, u32::from_le_bytes(*word));
            }
            return;
        }
        self.drain();
        self.ans.lock().nvme_write(offset, data);
    }
}

impl Drop for AnsNvme {
    fn drop(&mut self) {
        let _ = self.pending.send(NvmeWork::Stop);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Resettable for AnsNvme {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.drain();
        self.ans.lock().reset()
    }
}

impl Snapshot for AnsNvme {
    fn quiesce(&mut self) {
        self.drain();
        self.ans.lock().finish_flush();
    }

    fn state_id(&self) -> String {
        self.ans.lock().state_id()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        self.drain();
        let mut ans = self.ans.lock();
        ans.finish_flush();
        ans.save_state()
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        self.drain();
        self.ans.lock().restore_state(state)
    }
}

impl Resettable for Ans {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.generation.fetch_add(1, Ordering::Release);
        self.asc.reset()?;
        self.nvme.reset()?;
        self.nvme.set_linear(false);
        self.registers = Registers::default();
        self.words.lock().clear();
        self.held.clear();
        self.after_flush.clear();
        Ok(())
    }
}

// Same framing as CFI flash: magic, little-endian JSON length, JSON, raw blocks.
const SNAPSHOT_MAGIC: &[u8] = b"ANS\x01";

/// The coprocessor, the controller, the Apple registers and the slots that
/// wait, in one section.
impl Snapshot for Ans {
    fn state_id(&self) -> String {
        self.id.clone()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        let (nvme, store) = self.nvme.save_parts();
        let header = super::save_json(
            &self.id,
            &State {
                asc: self.asc.save_state()?,
                nvme,
                registers: Registers {
                    words: self.words.lock().clone(),
                    ..self.registers.clone()
                },
                held: self.held.clone(),
                after_flush: self.after_flush.clone(),
                ended_flush: None,
                ended: self.nvme.ended().clone(),
                sync_lost: self.nvme.sync_lost(),
            },
        )?;
        let Some(store) = store.filter(|store| !store.is_empty()) else {
            return Ok(header);
        };
        let mut bytes = SNAPSHOT_MAGIC.to_vec();
        bytes.extend((header.len() as u32).to_le_bytes());
        bytes.extend(header);
        store.save_into(&mut bytes);
        Ok(bytes)
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        let (header, blocks) = if let Some(body) = state.strip_prefix(SNAPSHOT_MAGIC) {
            let invalid = || DeviceError::State(format!("{}: truncated ANS state", self.id));
            let (len, body) = body.split_first_chunk::<4>().ok_or_else(invalid)?;
            let (header, blocks) = body
                .split_at_checked(u32::from_le_bytes(*len) as usize)
                .ok_or_else(invalid)?;
            (header, Some(blocks))
        } else {
            // Older snapshots include any written blocks in the NVMe JSON array.
            (state, None)
        };
        let state: State = super::load_json(&self.id, header)?;
        if state
            .held
            .iter()
            .chain(&state.after_flush)
            .map(|(qid, _)| *qid)
            .chain(state.ended_flush.iter().map(|ended| ended.sqid))
            .chain(state.ended.iter().map(|ended| ended.sqid))
            .any(|qid| qid > 1)
        {
            return Err(DeviceError::State(format!("{}: a queue past 1", self.id)));
        }
        self.asc.restore_state(&state.asc)?;
        self.nvme.restore_parts(&state.nvme, blocks)?;
        self.nvme
            .restore_ended(state.ended_flush.into_iter().chain(state.ended).collect());
        self.nvme.restore_sync_lost(state.sync_lost);
        self.registers = state.registers;
        *self.words.lock() = std::mem::take(&mut self.registers.words);
        let linear = self.linear();
        self.nvme.set_linear(linear);
        self.held = state.held;
        self.after_flush = state.after_flush;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
