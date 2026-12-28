//! The ANS2 against Linux's `apple.c` and U-Boot's `nvme_apple.c` (P3 of
//! phase asahi, card Z11): the boot of the coprocessor through its mailbox
//! in the order of each driver, the boot status, the controller's linear
//! queues with the NVMMU's TCBs, the refusals of the NVMMU, a full
//! completion queue, the SART in front of the coprocessor's own DMA, a
//! snapshot in the middle of the I/O and a reset, and the reads that go on
//! while a flush syncs (card #2865).

use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicBool, Ordering};

use super::*;
use crate::apple::asc::{CPU_CTRL, CPU_CTRL_START, MAILBOX};
use crate::apple::mailbox;
use crate::apple::rtkit::*;
use crate::apple::sart;

const RAM: u64 = 0x8_0000_0000;
const RAM_BYTES: usize = 16 << 20;
const DISK_BYTES: usize = 1 << 20;

const CRASHLOG: u64 = RAM + 0x10_0000;
const SYSLOG: u64 = RAM + 0x10_4000;
const IOREPORT: u64 = RAM + 0x10_8000;
const ASQ: u64 = RAM + 0x20_0000;
const ACQ: u64 = RAM + 0x20_1000;
const IOSQ: u64 = RAM + 0x20_2000;
const IOCQ: u64 = RAM + 0x20_4000;
const ATCB: u64 = RAM + 0x20_8000;
const IOTCB: u64 = RAM + 0x20_c000;
const DATA: u64 = RAM + 0x30_0000;
const LIST: u64 = RAM + 0x3f_0000;

#[derive(Clone)]
struct MemoryDisk(Arc<StdMutex<Vec<u8>>>);

impl DiskImage for MemoryDisk {
    fn size(&self) -> u64 {
        self.0.lock().unwrap().len() as u64
    }
    fn read_only(&self) -> bool {
        false
    }
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> vmlab_disk::Result<()> {
        let offset = offset as usize;
        buf.copy_from_slice(&self.0.lock().unwrap()[offset..offset + buf.len()]);
        Ok(())
    }
    fn write_at(&mut self, offset: u64, buf: &[u8]) -> vmlab_disk::Result<()> {
        let offset = offset as usize;
        self.0.lock().unwrap()[offset..offset + buf.len()].copy_from_slice(buf);
        Ok(())
    }
    fn flush(&mut self) -> vmlab_disk::Result<()> {
        drop(self.0.lock().unwrap());
        Ok(())
    }
    fn discard(&mut self, _: u64, _: u64) -> vmlab_disk::Result<()> {
        Ok(())
    }
    fn snapshots(&self) -> vmlab_disk::Result<Vec<vmlab_disk::SnapshotInfo>> {
        Ok(Vec::new())
    }
    fn snapshot_create(&mut self, _: &str, _: u64, _: u64) -> vmlab_disk::Result<()> {
        Err(vmlab_disk::Error::Unsupported("test disk".into()))
    }
    fn snapshot_apply(&mut self, _: &str) -> vmlab_disk::Result<vmlab_disk::SnapshotInfo> {
        Err(vmlab_disk::Error::Unsupported("test disk".into()))
    }
    fn snapshot_delete(&mut self, _: &str) -> vmlab_disk::Result<()> {
        Err(vmlab_disk::Error::Unsupported("test disk".into()))
    }
    fn write_vmstate(&mut self, _: u64, _: &[u8]) -> vmlab_disk::Result<()> {
        Err(vmlab_disk::Error::Unsupported("test disk".into()))
    }
    fn read_vmstate(&mut self, _: u64, _: &mut [u8]) -> vmlab_disk::Result<()> {
        Err(vmlab_disk::Error::Unsupported("test disk".into()))
    }
}

/// A disk whose flush is one sync that waits until the test opens its
/// gate (card #2865), as a host's `fdatasync` of the image behind a loaded
/// file system did for up to 20 s on helios.
#[derive(Clone)]
struct GatedFlushDisk {
    disk: MemoryDisk,
    /// How many syncs may pass.
    gate: Arc<(StdMutex<usize>, std::sync::Condvar)>,
    syncs: Arc<std::sync::atomic::AtomicUsize>,
    /// The syncs that the device started.
    started: Arc<std::sync::atomic::AtomicUsize>,
    /// The first sync fails, and each one after it works.
    fails_once: Arc<AtomicBool>,
    /// Has a writer, as a raw image does (card #2996).
    has_writer: bool,
    /// The writer waits while this holds.
    held: Arc<(StdMutex<bool>, std::sync::Condvar)>,
}

impl GatedFlushDisk {
    /// Every sync passes from now on.
    fn open(&self) {
        self.pass(usize::MAX);
    }

    /// Wait until the device started `count` syncs.
    fn wait_syncing(&self, count: usize) {
        let began = std::time::Instant::now();
        while self.started.load(Ordering::SeqCst) < count {
            assert!(
                began.elapsed() < std::time::Duration::from_secs(10),
                "no sync {count}"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// Hold the writes of the writer, or let them go.
    fn hold_writes(&self, hold: bool) {
        *self.held.0.lock().unwrap() = hold;
        self.held.1.notify_all();
    }

    /// `count` syncs more pass.
    fn pass(&self, count: usize) {
        let mut passes = self.gate.0.lock().unwrap();
        *passes = passes.saturating_add(count);
        self.gate.1.notify_all();
    }
}

impl DiskImage for GatedFlushDisk {
    fn size(&self) -> u64 {
        self.disk.size()
    }
    fn read_only(&self) -> bool {
        false
    }
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> vmlab_disk::Result<()> {
        self.disk.read_at(offset, buf)
    }
    fn write_at(&mut self, offset: u64, buf: &[u8]) -> vmlab_disk::Result<()> {
        self.disk.write_at(offset, buf)
    }
    fn flush(&mut self) -> vmlab_disk::Result<()> {
        unreachable!("the ANS2 behind its worker flushes in steps")
    }
    fn flush_start(&mut self) -> vmlab_disk::Result<vmlab_disk::FlushStep> {
        let started = self.started.clone();
        let gate = self.gate.clone();
        let syncs = self.syncs.clone();
        let fails_once = self.fails_once.clone();
        Ok(vmlab_disk::FlushStep::Sync(vmlab_disk::SyncJob::new(
            move || {
                started.fetch_add(1, Ordering::SeqCst);
                let mut passes = gate.0.lock().unwrap();
                while *passes == 0 {
                    passes = gate.1.wait(passes).unwrap();
                }
                *passes -= 1;
                drop(passes);
                syncs.fetch_add(1, Ordering::SeqCst);
                if fails_once.swap(false, Ordering::SeqCst) {
                    return Err(std::io::Error::other("the disk is gone"));
                }
                Ok(())
            },
        )))
    }
    fn writer(&self) -> vmlab_disk::Result<Option<vmlab_disk::ImageWriter>> {
        let mut disk = self.disk.clone();
        let held = self.held.clone();
        Ok(self.has_writer.then(|| {
            vmlab_disk::ImageWriter::new(move |offset, bytes| {
                let mut hold = held.0.lock().unwrap();
                while *hold {
                    hold = held.1.wait(hold).unwrap();
                }
                disk.write_at(offset, bytes).map_err(std::io::Error::other)
            })
        }))
    }
    fn discard(&mut self, _: u64, _: u64) -> vmlab_disk::Result<()> {
        Ok(())
    }
    fn snapshots(&self) -> vmlab_disk::Result<Vec<vmlab_disk::SnapshotInfo>> {
        Ok(Vec::new())
    }
    fn snapshot_create(&mut self, _: &str, _: u64, _: u64) -> vmlab_disk::Result<()> {
        Err(vmlab_disk::Error::Unsupported("test disk".into()))
    }
    fn snapshot_apply(&mut self, _: &str) -> vmlab_disk::Result<vmlab_disk::SnapshotInfo> {
        Err(vmlab_disk::Error::Unsupported("test disk".into()))
    }
    fn snapshot_delete(&mut self, _: &str) -> vmlab_disk::Result<()> {
        Err(vmlab_disk::Error::Unsupported("test disk".into()))
    }
    fn write_vmstate(&mut self, _: u64, _: &[u8]) -> vmlab_disk::Result<()> {
        Err(vmlab_disk::Error::Unsupported("test disk".into()))
    }
    fn read_vmstate(&mut self, _: u64, _: &mut [u8]) -> vmlab_disk::Result<()> {
        Err(vmlab_disk::Error::Unsupported("test disk".into()))
    }
}

#[derive(Default)]
struct Line(AtomicBool);

impl IrqLine for Line {
    fn set_level(&self, high: bool) {
        self.0.store(high, Ordering::SeqCst);
    }
}

struct Rig {
    ans: Ans,
    memory: GuestMemory,
    sart: Arc<Mutex<Sart>>,
    line: Arc<Line>,
    disk: MemoryDisk,
    /// The next entry of each completion queue, and its phase.
    cq: [(u64, bool); 2],
}

impl Rig {
    fn new() -> Self {
        let memory = GuestMemory::from_ranges(&[(GuestAddress(RAM), RAM_BYTES)]).unwrap();
        let line = Arc::new(Line::default());
        let sart = Arc::new(Mutex::new(Sart::new("apple/sart")));
        let disk = MemoryDisk(Arc::new(StdMutex::new(
            (0..DISK_BYTES)
                .map(|i| (i / 512) as u8 ^ (i as u8))
                .collect(),
        )));
        let ans = Rig::ans(&memory, &line, &disk, &sart);
        Self {
            ans,
            memory,
            sart,
            line,
            disk,
            cq: [(0, true); 2],
        }
    }

    fn ans(
        memory: &GuestMemory,
        line: &Arc<Line>,
        disk: &MemoryDisk,
        sart: &Arc<Mutex<Sart>>,
    ) -> Ans {
        Ans::new(
            "apple/ans",
            memory.clone(),
            line.clone(),
            Box::new(disk.clone()),
            "vmlab-ans",
            sart.clone(),
        )
        .unwrap()
    }

    fn asc_write(&mut self, offset: u64, value: u64) {
        self.ans.asc_write(offset, &value.to_le_bytes());
    }

    fn asc_read(&mut self, offset: u64) -> u64 {
        let mut bytes = [0; 8];
        self.ans.asc_read(offset, &mut bytes);
        u64::from_le_bytes(bytes)
    }

    fn asc_read32(&mut self, offset: u64) -> u32 {
        let mut bytes = [0; 4];
        self.ans.asc_read(offset, &mut bytes);
        u32::from_le_bytes(bytes)
    }

    fn send(&mut self, ep: u8, msg: u64) {
        self.asc_write(MAILBOX + mailbox::A2I_SEND0, msg);
        self.asc_write(MAILBOX + mailbox::A2I_SEND1, u64::from(ep));
    }

    /// Every message of I2A, as the mailbox driver polls.
    fn poll(&mut self) -> Vec<(u8, u64)> {
        let mut got = Vec::new();
        while self.asc_read32(MAILBOX + mailbox::I2A_CONTROL) & mailbox::CONTROL_EMPTY == 0 {
            let msg0 = self.asc_read(MAILBOX + mailbox::I2A_RECV0);
            let msg1 = self.asc_read(MAILBOX + mailbox::I2A_RECV1);
            got.push((msg1 as u8, msg0));
        }
        got
    }

    fn mgmt(&mut self, kind: u64, rest: u64) {
        self.send(EP_MGMT, with_kind(kind, rest));
    }

    /// The SART entry `n` for a buffer, as `apple_sart_add_allowed_region`.
    fn allow(&mut self, n: u64, address: u64, size: u64) {
        let mut sart = self.sart.lock();
        sart.write(sart::PADDR + 4 * n, &((address >> 12) as u32).to_le_bytes());
        sart.write(
            sart::CONFIG + 4 * n,
            &(0xff00_0000 | (size >> 12) as u32).to_le_bytes(),
        );
    }

    fn reg(&mut self, offset: u64) -> u32 {
        let mut bytes = [0; 4];
        self.ans.nvme_read(offset, &mut bytes);
        u32::from_le_bytes(bytes)
    }

    fn set(&mut self, offset: u64, value: u32) {
        self.ans.nvme_write(offset, &value.to_le_bytes());
    }

    fn set64(&mut self, offset: u64, value: u64) {
        self.ans.nvme_write(offset, &value.to_le_bytes());
    }

    fn put(&self, address: u64, bytes: &[u8]) {
        self.memory
            .write_slice(bytes, GuestAddress(address))
            .unwrap();
    }

    fn get(&self, address: u64, len: usize) -> Vec<u8> {
        let mut bytes = vec![0; len];
        self.memory
            .read_slice(&mut bytes, GuestAddress(address))
            .unwrap();
        bytes
    }

    /// Linux's boot of the coprocessor: `CPU_START`, then RTKit as
    /// `rtkit.c` holds it, with each buffer allowed through the SART.
    fn boot_as_linux(&mut self) {
        self.asc_write(CPU_CTRL, u64::from(CPU_CTRL_START));
        assert_eq!(
            self.poll(),
            [(EP_MGMT, with_kind(MGMT_HELLO, 11 | 12 << 16))]
        );
        self.mgmt(MGMT_HELLO_REPLY, 12 | 12 << 16);
        assert_eq!(
            self.poll(),
            [(EP_MGMT, with_kind(MGMT_EPMAP, 0b1_0110))],
            "the service endpoints"
        );
        self.mgmt(MGMT_EPMAP, EPMAP_MORE);
        // MC12c, stop S4: the second group of 32 has the one application
        // endpoint, which Linux never starts.
        assert_eq!(
            self.poll(),
            [(
                EP_MGMT,
                with_kind(
                    MGMT_EPMAP,
                    1 << (ENDPOINT % 32) | u64::from(ENDPOINT / 32) << 32 | EPMAP_LAST
                )
            )],
            "the application endpoint that the kernel of macOS waits for"
        );
        self.mgmt(MGMT_EPMAP, u64::from(ENDPOINT / 32) << 32 | EPMAP_LAST);
        for ep in [EP_CRASHLOG, EP_SYSLOG, EP_IOREPORT] {
            self.mgmt(MGMT_STARTEP, u64::from(ep) << 32 | STARTEP_FLAG);
        }
        let requests = self.poll();
        assert_eq!(requests.len(), 4, "{requests:x?}");
        for (n, (ep, iova)) in [
            (EP_CRASHLOG, CRASHLOG),
            (EP_SYSLOG, SYSLOG),
            (EP_IOREPORT, IOREPORT),
        ]
        .into_iter()
        .enumerate()
        {
            self.allow(n as u64, iova, 0x1000);
            self.send(ep, with_kind(BUFFER_REQUEST, BUFFER_PAGES << 44 | iova));
        }
        assert_eq!(
            self.poll(),
            [(
                EP_MGMT,
                with_kind(MGMT_SET_IOP_PWR_STATE_ACK, u64::from(PWR_ON))
            )]
        );
        assert_eq!(self.reg(BOOT_STATUS), BOOT_STATUS_OK);
        self.mgmt(MGMT_SET_AP_PWR_STATE, u64::from(PWR_ON));
        assert_eq!(
            self.poll(),
            [
                (EP_SYSLOG, with_kind(SYSLOG_LOG, 0)),
                (EP_MGMT, with_kind(MGMT_SET_AP_PWR_STATE, u64::from(PWR_ON))),
            ]
        );
    }

    /// `apple_nvme_reset_work` after the boot: linear queues, the NVMMU,
    /// the admin queue of two entries and its TCBs, the enable.
    fn enable_as_linux(&mut self) {
        self.set(LINEAR_SQ_CTRL, LINEAR_SQ_EN);
        self.set(MAX_PEND_CMDS_CTRL, 64 | 64 << 16);
        self.set(NVMMU_NUM_TCBS, 63);
        let ctrl = self.reg(UNKNOWN_CTRL);
        self.set(UNKNOWN_CTRL, ctrl & !PRP_NULL_CHECK);
        self.set(0x24, 1 | 1 << 16);
        self.set64(0x28, ASQ);
        self.set64(0x30, ACQ);
        self.set64(NVMMU_ASQ_TCB_BASE, ATCB);
        self.set64(NVMMU_IOSQ_TCB_BASE, IOTCB);
        self.set(0x14, 0x0046_0001);
        assert_eq!(self.reg(0x1c) & 3, 1, "CSTS.RDY");
    }

    /// `apple_nvme_submit_cmd_t8103`: the TCB, the entry at the tag, the
    /// tag to the doorbell.
    #[allow(clippy::too_many_arguments)]
    fn submit(
        &mut self,
        qid: usize,
        tag: u32,
        opcode: u8,
        nsid: u32,
        prp: (u64, u64),
        cdw: [u32; 6],
    ) {
        self.stage(qid, tag, opcode, nsid, prp, cdw);
        self.set(
            if qid == 0 {
                LINEAR_ASQ_DB
            } else {
                LINEAR_IOSQ_DB
            },
            tag,
        );
    }

    /// The TCB and the entry of a command at its tag, with no doorbell.
    fn stage(&self, qid: usize, tag: u32, opcode: u8, nsid: u32, prp: (u64, u64), cdw: [u32; 6]) {
        let mut tcb = [0u8; 128];
        tcb[0] = opcode;
        tcb[1] = if opcode & 1 != 0 { 2 } else { 1 };
        tcb[2] = tag as u8;
        tcb[0x18..0x20].copy_from_slice(&prp.0.to_le_bytes());
        tcb[0x20..0x28].copy_from_slice(&prp.1.to_le_bytes());
        let (sq, tcbs) = if qid == 0 { (ASQ, ATCB) } else { (IOSQ, IOTCB) };
        self.put(tcbs + u64::from(tag) * 128, &tcb);
        let mut entry = [0u8; 64];
        entry[0] = opcode;
        entry[2..4].copy_from_slice(&(tag as u16).to_le_bytes());
        entry[4..8].copy_from_slice(&nsid.to_le_bytes());
        entry[24..32].copy_from_slice(&prp.0.to_le_bytes());
        entry[32..40].copy_from_slice(&prp.1.to_le_bytes());
        for (i, word) in cdw.iter().enumerate() {
            entry[40 + 4 * i..44 + 4 * i].copy_from_slice(&word.to_le_bytes());
        }
        self.put(sq + u64::from(tag) * 64, &entry);
    }

    /// The next completion of queue `qid`: its command id and its status,
    /// consumed with the head doorbell and the NVMMU's invalidation.
    fn complete(&mut self, qid: usize, depth: u64) -> Option<(u16, u16)> {
        let (index, phase) = self.cq[qid];
        let base = if qid == 0 { ACQ } else { IOCQ };
        let entry = self.get(base + index * 16, 16);
        let status = u16::from_le_bytes([entry[14], entry[15]]);
        if (status & 1 != 0) != phase {
            return None;
        }
        let cid = u16::from_le_bytes([entry[12], entry[13]]);
        assert_eq!(
            u16::from_le_bytes([entry[10], entry[11]]),
            qid as u16,
            "the SQ id"
        );
        let next = (index + 1) % depth;
        self.cq[qid] = (next, if next == 0 { !phase } else { phase });
        self.set(NVMMU_TCB_INVAL, u32::from(cid));
        assert_eq!(self.reg(NVMMU_TCB_STAT), 0);
        self.set(0x1000 + 8 * qid as u64 + 4, next as u32);
        Some((cid, status >> 1))
    }

    /// The I/O queue pair of 64 entries, as `apple_nvme_create_cq` and
    /// `apple_nvme_create_sq`.
    fn io_queues(&mut self, depth: u32) {
        self.submit(
            0,
            0,
            0x05,
            0,
            (IOCQ, 0),
            [1 | (depth - 1) << 16, 3, 0, 0, 0, 0],
        );
        assert_eq!(self.complete(0, 2), Some((0, 0)));
        self.submit(
            0,
            0,
            0x01,
            0,
            (IOSQ, 0),
            [1 | (depth - 1) << 16, 1 | 1 << 16, 0, 0, 0, 0],
        );
        assert_eq!(self.complete(0, 2), Some((0, 0)));
    }
}

#[test]
fn nvme_doorbells_and_tcb_status_do_not_wait_for_backing_io() {
    let mut rig = Rig::new();
    rig.boot_as_linux();
    rig.enable_as_linux();
    rig.io_queues(64);
    rig.submit(1, 3, 0x02, 1, (DATA, 0), [0; 6]);
    assert_eq!(rig.complete(1, 64), Some((3, 0)));
    let expected = rig.get(DATA, 4096);
    rig.put(DATA, &[0; 4096]);

    let mut nvme = AnsNvme::new(Arc::new(Mutex::new(rig.ans))).unwrap();
    let disk = rig.disk.0.lock().unwrap();
    nvme.write(LINEAR_IOSQ_DB, &3u32.to_le_bytes());
    nvme.write(NVMMU_TCB_INVAL, &3u32.to_le_bytes());
    let mut status = [0xff; 4];
    nvme.read(NVMMU_TCB_STAT, &mut status);
    assert_eq!(status, [0; 4]);
    let mut completion = [0; 16];
    rig.memory
        .read_slice(&mut completion, GuestAddress(IOCQ + 16))
        .unwrap();
    assert_eq!(completion, [0; 16]);
    assert!(!rig.line.0.load(Ordering::SeqCst), "no CQ entry to signal");
    drop(disk);

    nvme.quiesce();
    rig.memory
        .read_slice(&mut completion, GuestAddress(IOCQ + 16))
        .unwrap();
    assert_eq!(&completion[12..16], &[3, 0, 1, 0]);
    assert!(
        rig.line.0.load(Ordering::SeqCst),
        "the CQ entry raised INTx"
    );
    let mut data = vec![0; 4096];
    rig.memory
        .read_slice(&mut data, GuestAddress(DATA))
        .unwrap();
    assert_eq!(data, expected);
}

#[test]
fn flush_posts_its_completion_and_interrupt_after_backing_io_returns() {
    let mut rig = Rig::new();
    rig.boot_as_linux();
    rig.enable_as_linux();
    rig.io_queues(64);
    rig.submit(1, 3, 0x00, 1, (0, 0), [0; 6]);
    assert_eq!(rig.complete(1, 64), Some((3, 0)));

    let ans = Arc::new(Mutex::new(rig.ans));
    let mut nvme = AnsNvme::new(ans.clone()).unwrap();
    let disk = rig.disk.0.lock().unwrap();
    nvme.write(LINEAR_IOSQ_DB, &3u32.to_le_bytes());
    while ans.try_lock().is_some() {
        std::thread::yield_now();
    }
    let mut completion = [0; 16];
    rig.memory
        .read_slice(&mut completion, GuestAddress(IOCQ + 16))
        .unwrap();
    assert_eq!(completion, [0; 16]);
    assert!(!rig.line.0.load(Ordering::SeqCst));
    drop(disk);

    nvme.quiesce();
    rig.memory
        .read_slice(&mut completion, GuestAddress(IOCQ + 16))
        .unwrap();
    assert_eq!(&completion[12..16], &[3, 0, 1, 0]);
    assert!(rig.line.0.load(Ordering::SeqCst));
    nvme.write(IO_CQ_HEAD, &2u32.to_le_bytes());
    assert!(!rig.line.0.load(Ordering::SeqCst));
}

/// The command id and the status of entry `index` of the I/O completion
/// queue, once the controller posted it (phase `true` on the first lap).
fn posted(memory: &GuestMemory, index: u64) -> Option<(u16, u16)> {
    let mut entry = [0; 16];
    memory
        .read_slice(&mut entry, GuestAddress(IOCQ + index * 16))
        .unwrap();
    let status = u16::from_le_bytes([entry[14], entry[15]]);
    (status & 1 != 0).then(|| (u16::from_le_bytes([entry[12], entry[13]]), status >> 1))
}

/// The same as [`posted`], once the entry is there.
fn wait_posted(memory: &GuestMemory, index: u64) -> (u16, u16) {
    let started = std::time::Instant::now();
    loop {
        if let Some(entry) = posted(memory, index) {
            return entry;
        }
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "no completion at {index}"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// TS7 of phase macos-m1 (TB7): while the sync of the host is held, the
/// device answers a flush only for an image whose maker syncs it. For each
/// other image the flush waits, as card #3047 decided.
#[test]
fn a_flush_is_answered_before_the_host_synced_only_when_the_maker_syncs() {
    let folder = tempfile::tempdir().unwrap();
    for by_maker in [false, true] {
        let path = folder.path().join(format!("{by_maker}.img"));
        std::fs::write(&path, vec![0; 1 << 20]).unwrap();
        let gate = Arc::new((StdMutex::new(false), std::sync::Condvar::new()));
        let held = gate.clone();
        let mut syncs = vmlab_disk::Syncs::by(move |_| {
            let open = held.0.lock().unwrap();
            drop(held.1.wait_while(open, |open| !*open).unwrap());
            Ok(())
        });
        if by_maker {
            syncs = syncs.left_to_the_maker();
        }
        let image = vmlab_disk::open_with(&path, vmlab_disk::Format::Raw, false, syncs).unwrap();
        let mut rig = Rig::new();
        rig.ans = Ans::new(
            "apple/ans",
            rig.memory.clone(),
            rig.line.clone(),
            image,
            "vmlab-ans",
            rig.sart.clone(),
        )
        .unwrap();
        rig.boot_as_linux();
        rig.enable_as_linux();
        rig.io_queues(64);
        // A write of block 0, then a flush. The write has a thread of its own,
        // so the flush is submitted once the write is complete.
        rig.put(DATA, &[0xa5; 4096]);
        rig.stage(1, 1, 0x01, 1, (DATA, 0), [0; 6]);
        rig.stage(1, 2, 0x00, 1, (0, 0), [0; 6]);
        let mut nvme = AnsNvme::new(Arc::new(Mutex::new(rig.ans))).unwrap();
        nvme.write(LINEAR_IOSQ_DB, &1u32.to_le_bytes());
        assert_eq!(wait_posted(&rig.memory, 0), (1, 0), "the write");
        nvme.write(LINEAR_IOSQ_DB, &2u32.to_le_bytes());
        if !by_maker {
            std::thread::sleep(std::time::Duration::from_millis(100));
            assert_eq!(posted(&rig.memory, 1), None, "the flush waits");
            *gate.0.lock().unwrap() = true;
            gate.1.notify_all();
        }
        assert_eq!(wait_posted(&rig.memory, 1), (2, 0), "the flush");
        assert_eq!(std::fs::read(&path).unwrap()[..4096], [0xa5; 4096]);
    }
}

/// Card #2865: while the sync of a flush waits for the host's storage, a
/// read submitted after the flush completes, and a write waits for the
/// flush and runs after it on an image without a writer (a qcow2 one). Before the fix the worker ran the sync under
/// the controller, and the read waited behind it as long as the host took.
#[test]
fn a_read_completes_while_a_flush_syncs_and_a_write_waits_for_the_flush() {
    let mut rig = Rig::new();
    let disk = GatedFlushDisk {
        disk: rig.disk.clone(),
        gate: Arc::default(),
        syncs: Arc::default(),
        started: Arc::default(),
        fails_once: Arc::default(),
        has_writer: false,
        held: Arc::default(),
    };
    rig.ans = Ans::new(
        "apple/ans",
        rig.memory.clone(),
        rig.line.clone(),
        Box::new(disk.clone()),
        "vmlab-ans",
        rig.sart.clone(),
    )
    .unwrap();
    rig.boot_as_linux();
    rig.enable_as_linux();
    rig.io_queues(64);
    let block1 = rig.disk.0.lock().unwrap()[4096..8192].to_vec();
    let block0 = rig.disk.0.lock().unwrap()[..4096].to_vec();
    rig.put(DATA + 0x1000, &[0xa5; 4096]);
    // Tag 1 a flush, tag 2 a read of block 1, tag 3 a write of block 0.
    rig.stage(1, 1, 0x00, 1, (0, 0), [0; 6]);
    rig.stage(1, 2, 0x02, 1, (DATA, 0), [1, 0, 0, 0, 0, 0]);
    rig.stage(1, 3, 0x01, 1, (DATA + 0x1000, 0), [0; 6]);

    let ans = Arc::new(Mutex::new(rig.ans));
    let mut nvme = AnsNvme::new(ans.clone()).unwrap();
    for tag in 1u32..=3 {
        nvme.write(LINEAR_IOSQ_DB, &tag.to_le_bytes());
    }
    let started = std::time::Instant::now();
    while posted(&rig.memory, 0).is_none() {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "the read waits behind the flush's sync"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(posted(&rig.memory, 0), Some((2, 0)), "the read first");
    let mut read = vec![0; 4096];
    rig.memory
        .read_slice(&mut read, GuestAddress(DATA))
        .unwrap();
    assert_eq!(read, block1);
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert_eq!(posted(&rig.memory, 1), None, "the flush still syncs");
    assert_eq!(
        rig.disk.0.lock().unwrap()[..4096],
        block0[..],
        "the write waits for the flush"
    );
    // A register read of the controller does not wait for the sync.
    let mut csts = [0; 4];
    nvme.read(0x1c, &mut csts);
    assert_eq!(csts[0] & 1, 1);

    disk.open();
    let started = std::time::Instant::now();
    while posted(&rig.memory, 2).is_none() {
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(posted(&rig.memory, 1), Some((1, 0)), "then the flush");
    assert_eq!(posted(&rig.memory, 2), Some((3, 0)), "then the write");
    assert_eq!(rig.disk.0.lock().unwrap()[..4096], [0xa5; 4096][..]);
    assert_eq!(disk.syncs.load(Ordering::SeqCst), 1);
    assert!(rig.line.0.load(Ordering::SeqCst));
}

/// A rig whose I/O queues of `depth` entries are on a disk with a gate,
/// which has a writer.
fn gated_rig(depth: u32) -> (Rig, GatedFlushDisk) {
    gated_rig_on(depth, true)
}

fn gated_rig_on(depth: u32, has_writer: bool) -> (Rig, GatedFlushDisk) {
    let mut rig = Rig::new();
    let disk = GatedFlushDisk {
        disk: rig.disk.clone(),
        gate: Arc::default(),
        syncs: Arc::default(),
        started: Arc::default(),
        fails_once: Arc::default(),
        has_writer,
        held: Arc::default(),
    };
    rig.ans = gated_ans(&rig.memory, &rig.line, &disk, &rig.sart);
    rig.boot_as_linux();
    rig.enable_as_linux();
    rig.io_queues(depth);
    (rig, disk)
}

/// Card #2996: on an image with a writer a write, a
/// write of zeroes and a deallocation complete while a flush waits for the
/// host's storage, as on a real controller. Before the fix each waited for
/// the flush. A command of the admin queue never did.
#[test]
fn writes_complete_while_a_flush_syncs_on_an_image_with_a_writer() {
    let (rig, disk) = gated_rig(64);
    rig.put(DATA, &[0xa5; 4096]);
    // One range of a deallocation: block 3.
    let mut range = [0; 16];
    range[4..8].copy_from_slice(&1u32.to_le_bytes());
    range[8..16].copy_from_slice(&3u64.to_le_bytes());
    rig.put(DATA + 0x1000, &range);
    rig.stage(1, 1, 0x00, 1, (0, 0), [0; 6]);
    rig.stage(1, 2, 0x01, 1, (DATA, 0), [0; 6]);
    rig.stage(1, 3, 0x08, 1, (0, 0), [1, 0, 0, 0, 0, 0]);
    rig.stage(1, 4, 0x09, 1, (DATA + 0x1000, 0), [0, 4, 0, 0, 0, 0]);
    rig.stage(
        0,
        0,
        0x02,
        1,
        (DATA + 0x2000, 0),
        [2 | 127 << 16, 0, 0, 0, 0, 0],
    );
    let mut nvme = AnsNvme::new(Arc::new(Mutex::new(rig.ans))).unwrap();
    for tag in 1u32..=4 {
        nvme.write(LINEAR_IOSQ_DB, &tag.to_le_bytes());
    }
    // The SMART log on the admin queue: its temperature, as `nvme/mod.rs`
    // has it, is at byte 1.
    nvme.write(LINEAR_ASQ_DB, &0u32.to_le_bytes());
    nvme.drain();
    let mut smart = [0; 3];
    rig.memory
        .read_slice(&mut smart, GuestAddress(DATA + 0x2000))
        .unwrap();
    assert_eq!(smart, [0, 0x43, 0x01], "the admin queue goes on");
    let mut entries = [0, 1, 2].map(|n| wait_posted(&rig.memory, n));
    entries.sort_unstable();
    assert_eq!(entries, [(2, 0), (3, 0), (4, 0)]);
    assert_eq!(posted(&rig.memory, 3), None, "the flush still syncs");
    assert_eq!(rig.disk.0.lock().unwrap()[..4096], [0xa5; 4096][..]);
    assert_eq!(rig.disk.0.lock().unwrap()[4096..8192], [0; 4096][..]);

    disk.open();
    nvme.quiesce();
    assert_eq!(posted(&rig.memory, 3), Some((1, 0)), "the flush last");
    assert_eq!(disk.syncs.load(Ordering::SeqCst), 1);
}

/// Card #2996: a write that the host holds does not keep the reads and the
/// flushes behind it waiting. Before the fix the worker wrote itself, and
/// everything behind the write waited as long.
#[test]
fn a_read_and_a_flush_pass_a_write_that_the_host_holds() {
    let (rig, disk) = gated_rig(64);
    let block1 = rig.disk.0.lock().unwrap()[4096..8192].to_vec();
    let block0 = rig.disk.0.lock().unwrap()[..4096].to_vec();
    rig.put(DATA, &[0xa5; 4096]);
    rig.stage(1, 1, 0x01, 1, (DATA, 0), [0; 6]);
    rig.stage(1, 2, 0x02, 1, (DATA + 0x1000, 0), [1, 0, 0, 0, 0, 0]);
    rig.stage(1, 3, 0x00, 1, (0, 0), [0; 6]);
    disk.hold_writes(true);
    disk.open();
    let mut nvme = AnsNvme::new(Arc::new(Mutex::new(rig.ans))).unwrap();
    for tag in 1u32..=3 {
        nvme.write(LINEAR_IOSQ_DB, &tag.to_le_bytes());
    }
    assert_eq!(wait_posted(&rig.memory, 0), (2, 0), "the read");
    assert_eq!(wait_posted(&rig.memory, 1), (3, 0), "the flush");
    let mut read = vec![0; 4096];
    rig.memory
        .read_slice(&mut read, GuestAddress(DATA + 0x1000))
        .unwrap();
    assert_eq!(read, block1);
    assert_eq!(rig.disk.0.lock().unwrap()[..4096], block0[..]);

    disk.hold_writes(false);
    assert_eq!(wait_posted(&rig.memory, 2), (1, 0), "then the write");
    assert_eq!(rig.disk.0.lock().unwrap()[..4096], [0xa5; 4096][..]);
    nvme.quiesce();
}

/// Card #2996: a snapshot waits for the writes in flight, and keeps the one
/// whose completion waits for room.
#[test]
fn a_snapshot_waits_for_the_writes_in_flight_and_keeps_a_completion_without_room() {
    let (rig, disk) = gated_rig(4);
    rig.put(DATA, &[0x3c; 4096]);
    for tag in 0..=3 {
        rig.stage(1, tag, 0x01, 1, (DATA, 0), [tag, 0, 0, 0, 0, 0]);
    }
    disk.hold_writes(true);
    let mut nvme = AnsNvme::new(Arc::new(Mutex::new(rig.ans))).unwrap();
    for tag in 0u32..=3 {
        nvme.write(LINEAR_IOSQ_DB, &tag.to_le_bytes());
    }
    nvme.drain();
    assert_eq!(posted(&rig.memory, 0), None);
    let opener = {
        let disk = disk.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(50));
            disk.hold_writes(false);
        })
    };
    nvme.quiesce();
    opener.join().unwrap();
    assert_eq!(rig.disk.0.lock().unwrap()[..4 * 4096], [0x3c; 4 * 4096][..]);
    let saved = nvme.save_state().unwrap();
    drop(nvme);
    // The queue of four entries holds three.
    assert_eq!(
        [0, 1, 2, 3].map(|n| posted(&rig.memory, n)),
        [Some((0, 0)), Some((1, 0)), Some((2, 0)), None]
    );
    let ans = gated_ans(&rig.memory, &rig.line, &disk, &rig.sart);
    let mut nvme = AnsNvme::new(Arc::new(Mutex::new(ans))).unwrap();
    nvme.restore_state(&saved).unwrap();
    nvme.write(IO_CQ_HEAD, &3u32.to_le_bytes());
    assert_eq!(wait_posted(&rig.memory, 3), (3, 0));
}

/// A disk of 256 MiB that keeps no data and notes the writes it gets: the
/// bytes in all and the largest buffer.
#[derive(Clone)]
struct HugeDisk {
    has_writer: bool,
    seen: Arc<StdMutex<(u64, usize)>>,
}

impl HugeDisk {
    const SIZE: u64 = 256 << 20;

    fn note(&self, bytes: &[u8]) {
        assert!(bytes.iter().all(|byte| *byte == 0));
        let mut seen = self.seen.lock().unwrap();
        *seen = (seen.0 + bytes.len() as u64, seen.1.max(bytes.len()));
    }
}

impl DiskImage for HugeDisk {
    fn size(&self) -> u64 {
        Self::SIZE
    }
    fn read_only(&self) -> bool {
        false
    }
    fn read_at(&mut self, _: u64, buf: &mut [u8]) -> vmlab_disk::Result<()> {
        buf.fill(0);
        Ok(())
    }
    fn write_at(&mut self, _: u64, buf: &[u8]) -> vmlab_disk::Result<()> {
        self.note(buf);
        Ok(())
    }
    fn flush(&mut self) -> vmlab_disk::Result<()> {
        Ok(())
    }
    fn writer(&self) -> vmlab_disk::Result<Option<vmlab_disk::ImageWriter>> {
        let disk = self.clone();
        Ok(self.has_writer.then(|| {
            vmlab_disk::ImageWriter::new(move |_, bytes| {
                disk.note(bytes);
                Ok(())
            })
        }))
    }
    fn discard(&mut self, _: u64, _: u64) -> vmlab_disk::Result<()> {
        Ok(())
    }
    fn snapshots(&self) -> vmlab_disk::Result<Vec<vmlab_disk::SnapshotInfo>> {
        Ok(Vec::new())
    }
    fn snapshot_create(&mut self, _: &str, _: u64, _: u64) -> vmlab_disk::Result<()> {
        Err(vmlab_disk::Error::Unsupported("test disk".into()))
    }
    fn snapshot_apply(&mut self, _: &str) -> vmlab_disk::Result<vmlab_disk::SnapshotInfo> {
        Err(vmlab_disk::Error::Unsupported("test disk".into()))
    }
    fn snapshot_delete(&mut self, _: &str) -> vmlab_disk::Result<()> {
        Err(vmlab_disk::Error::Unsupported("test disk".into()))
    }
    fn write_vmstate(&mut self, _: u64, _: &[u8]) -> vmlab_disk::Result<()> {
        Err(vmlab_disk::Error::Unsupported("test disk".into()))
    }
    fn read_vmstate(&mut self, _: u64, _: &mut [u8]) -> vmlab_disk::Result<()> {
        Err(vmlab_disk::Error::Unsupported("test disk".into()))
    }
}

/// The largest write of zeroes, 65536 blocks of 4 KiB, reaches the image in
/// pieces: no buffer comes near the 64 MiB that the writes in flight may
/// hold. Before the fix one buffer held the 256 MiB.
#[test]
fn the_largest_write_of_zeroes_reaches_the_image_in_pieces() {
    for has_writer in [true, false] {
        let mut rig = Rig::new();
        let disk = HugeDisk {
            has_writer,
            seen: Arc::default(),
        };
        rig.ans = Ans::new(
            "apple/ans",
            rig.memory.clone(),
            rig.line.clone(),
            Box::new(disk.clone()),
            "vmlab-ans",
            rig.sart.clone(),
        )
        .unwrap();
        rig.boot_as_linux();
        rig.enable_as_linux();
        rig.io_queues(64);
        rig.stage(1, 1, 0x08, 1, (0, 0), [0, 0, 0xffff, 0, 0, 0]);
        let mut nvme = AnsNvme::new(Arc::new(Mutex::new(rig.ans))).unwrap();
        nvme.write(LINEAR_IOSQ_DB, &1u32.to_le_bytes());
        nvme.quiesce();
        assert_eq!(posted(&rig.memory, 0), Some((1, 0)));
        let (written, largest) = *disk.seen.lock().unwrap();
        assert_eq!(written, HugeDisk::SIZE);
        assert!(largest <= 1 << 20, "a buffer of {largest} bytes");
    }
}

/// Card #2996: the flushes that waited for a flush in flight share the next
/// sync, which starts after all of them were sent. A flush that arrives
/// while that sync runs gets one of its own. Before the fix each flush had
/// its own sync, one after the other.
#[test]
fn flushes_that_wait_together_share_the_next_sync() {
    let (rig, disk) = gated_rig(64);
    for tag in 1..=5 {
        rig.stage(1, tag, 0x00, 1, (0, 0), [0; 6]);
    }
    let mut nvme = AnsNvme::new(Arc::new(Mutex::new(rig.ans))).unwrap();
    for tag in 1u32..=4 {
        nvme.write(LINEAR_IOSQ_DB, &tag.to_le_bytes());
    }
    nvme.drain();
    let wait = |index| Some(wait_posted(&rig.memory, index));
    // One sync passes the gate: the first flush ends alone.
    disk.pass(1);
    assert_eq!(wait(0), Some((1, 0)));
    nvme.write(LINEAR_IOSQ_DB, &5u32.to_le_bytes());
    nvme.drain();
    assert_eq!(posted(&rig.memory, 1), None, "the second sync runs");
    disk.pass(1);
    assert_eq!([wait(1), wait(2), wait(3)], [2, 3, 4].map(|n| Some((n, 0))));
    nvme.drain();
    assert_eq!(posted(&rig.memory, 4), None, "it was sent during that sync");
    assert_eq!(disk.syncs.load(Ordering::SeqCst), 2);
    disk.open();
    nvme.quiesce();
    assert_eq!(posted(&rig.memory, 4), Some((5, 0)));
    assert_eq!(disk.syncs.load(Ordering::SeqCst), 3);
}

/// Card #2996: flushes that share a sync and end without room in their
/// completion queue all keep its status, in a snapshot too.
#[test]
fn flushes_that_share_a_sync_wait_for_room_and_stay_in_a_snapshot() {
    let (rig, disk) = gated_rig(4);
    for tag in 0..=3 {
        rig.stage(1, tag, 0x00, 1, (0, 0), [0; 6]);
    }
    let mut nvme = AnsNvme::new(Arc::new(Mutex::new(rig.ans))).unwrap();
    for tag in 0u32..=3 {
        nvme.write(LINEAR_IOSQ_DB, &tag.to_le_bytes());
    }
    nvme.drain();
    disk.open();
    nvme.quiesce();
    // The queue of four entries holds three: the last flush waits.
    assert_eq!(
        [0, 1, 2, 3].map(|n| posted(&rig.memory, n)),
        [Some((0, 0)), Some((1, 0)), Some((2, 0)), None]
    );
    let saved = nvme.save_state().unwrap();
    let mut state: serde_json::Value = serde_json::from_slice(&saved).unwrap();
    assert_eq!(state["ended"][0]["cid"], 3);
    state["ended"][0]["sqid"] = 2.into();
    let bad = serde_json::to_vec(&state).unwrap();
    drop(nvme);
    let ans = gated_ans(&rig.memory, &rig.line, &disk, &rig.sart);
    let mut nvme = AnsNvme::new(Arc::new(Mutex::new(ans))).unwrap();
    assert!(nvme.restore_state(&bad).is_err(), "a queue past 1");
    nvme.restore_state(&saved).unwrap();
    nvme.write(IO_CQ_HEAD, &3u32.to_le_bytes());
    nvme.quiesce();
    assert_eq!(posted(&rig.memory, 3), Some((3, 0)));
    assert_eq!(disk.syncs.load(Ordering::SeqCst), 2, "one sync for three");
}

/// Card #2996: the host reports an error of its storage to one sync. When
/// the sync that a write overlapped fails, the flush after that write, which
/// covers it, fails too, also over a snapshot, and the one after works.
/// Without an overlapping write only the flush whose sync failed fails.
#[test]
fn a_failed_sync_that_a_write_overlapped_fails_the_flush_that_covers_the_write() {
    for (overlapped, second) in [(true, 0x06), (false, 0)] {
        let (rig, disk) = gated_rig(64);
        disk.fails_once.store(true, Ordering::SeqCst);
        rig.stage(1, 1, 0x00, 1, (0, 0), [0; 6]);
        rig.stage(1, 2, 0x01, 1, (DATA, 0), [0; 6]);
        rig.stage(1, 3, 0x00, 1, (0, 0), [0; 6]);
        rig.stage(1, 4, 0x00, 1, (0, 0), [0; 6]);
        let mut nvme = AnsNvme::new(Arc::new(Mutex::new(rig.ans))).unwrap();
        nvme.write(LINEAR_IOSQ_DB, &1u32.to_le_bytes());
        if overlapped {
            nvme.write(LINEAR_IOSQ_DB, &2u32.to_le_bytes());
            assert_eq!(wait_posted(&rig.memory, 0), (2, 0));
        }
        nvme.drain();
        disk.open();
        nvme.quiesce();
        let saved = nvme.save_state().unwrap();
        drop(nvme);
        let ans = gated_ans(&rig.memory, &rig.line, &disk, &rig.sart);
        let mut nvme = AnsNvme::new(Arc::new(Mutex::new(ans))).unwrap();
        nvme.restore_state(&saved).unwrap();
        for tag in [3u32, 4] {
            nvme.write(LINEAR_IOSQ_DB, &tag.to_le_bytes());
            nvme.quiesce();
        }
        let first = u64::from(overlapped);
        assert_eq!(posted(&rig.memory, first), Some((1, 0x06)));
        assert_eq!(posted(&rig.memory, first + 1), Some((3, second)));
        assert_eq!(posted(&rig.memory, first + 2), Some((4, 0)));
    }
}

/// A write that completes after the guest sent a flush and before the sync of
/// that flush starts: the flush does not cover it, so when the sync fails,
/// the next flush fails too, and the one after works. Before the fix only a
/// write that had not returned at the start of the sync counted.
#[test]
fn a_failed_sync_fails_the_next_flush_for_a_write_that_completed_before_its_start() {
    let (rig, disk) = gated_rig(64);
    rig.stage(1, 1, 0x00, 1, (0, 0), [0; 6]);
    rig.stage(1, 2, 0x00, 1, (0, 0), [0; 6]);
    rig.stage(1, 3, 0x01, 1, (DATA, 0), [0; 6]);
    rig.stage(1, 4, 0x00, 1, (0, 0), [0; 6]);
    rig.stage(1, 5, 0x00, 1, (0, 0), [0; 6]);
    let mut nvme = AnsNvme::new(Arc::new(Mutex::new(rig.ans))).unwrap();
    // The second flush waits for the first, and the write completes.
    for tag in 1u32..=3 {
        nvme.write(LINEAR_IOSQ_DB, &tag.to_le_bytes());
    }
    assert_eq!(wait_posted(&rig.memory, 0), (3, 0));
    disk.pass(1);
    assert_eq!(wait_posted(&rig.memory, 1), (1, 0));
    // The sync of the second flush fails.
    disk.fails_once.store(true, Ordering::SeqCst);
    disk.open();
    assert_eq!(wait_posted(&rig.memory, 2), (2, 0x06));
    for (tag, index, status) in [(4u32, 3, 0x06), (5, 4, 0)] {
        nvme.write(LINEAR_IOSQ_DB, &tag.to_le_bytes());
        assert_eq!(wait_posted(&rig.memory, index), (tag as u16, status));
    }
}

/// A controller reset gives up a flush whose sync then fails. The next flush
/// reports it, also over a snapshot, and the one after works. Reads and writes
/// after the reset do not wait for that sync. Before the fix nobody heard of
/// the failure.
#[test]
fn the_flush_after_a_controller_reset_reports_the_sync_that_the_reset_gave_up() {
    for (has_writer, snapshot) in [(true, false), (true, true), (false, false)] {
        let mut rig = Rig::new();
        let disk = GatedFlushDisk {
            disk: rig.disk.clone(),
            gate: Arc::default(),
            syncs: Arc::default(),
            started: Arc::default(),
            fails_once: Arc::new(AtomicBool::new(true)),
            has_writer,
            held: Arc::default(),
        };
        rig.ans = gated_ans(&rig.memory, &rig.line, &disk, &rig.sart);
        rig.boot_as_linux();
        rig.enable_as_linux();
        rig.io_queues(64);
        rig.stage(1, 1, 0x00, 1, (0, 0), [0; 6]);
        let spare = gated_ans(&rig.memory, &rig.line, &disk, &rig.sart);
        let ans = std::mem::replace(&mut rig.ans, spare);
        let mut nvme = AnsNvme::new(Arc::new(Mutex::new(ans))).unwrap();
        nvme.write(LINEAR_IOSQ_DB, &1u32.to_le_bytes());
        nvme.drain();
        // CC.EN off and on, and the queues again.
        let mut cc = [0; 4];
        nvme.read(0x14, &mut cc);
        nvme.write(0x14, &0u32.to_le_bytes());
        rig.put(IOCQ, &[0; 64 * 16]);
        rig.put(ACQ, &[0; 2 * 16]);
        nvme.write(0x14, &cc);
        rig.stage(0, 0, 0x05, 0, (IOCQ, 0), [1 | 63 << 16, 3, 0, 0, 0, 0]);
        nvme.write(LINEAR_ASQ_DB, &0u32.to_le_bytes());
        nvme.drain();
        nvme.write(0x1004, &1u32.to_le_bytes());
        rig.stage(
            0,
            0,
            0x01,
            0,
            (IOSQ, 0),
            [1 | 63 << 16, 1 | 1 << 16, 0, 0, 0, 0],
        );
        nvme.write(LINEAR_ASQ_DB, &0u32.to_le_bytes());
        nvme.drain();
        nvme.write(0x1004, &0u32.to_le_bytes());
        rig.stage(1, 2, 0x01, 1, (DATA, 0), [0; 6]);
        rig.stage(1, 3, 0x00, 1, (0, 0), [0; 6]);
        rig.stage(1, 4, 0x00, 1, (0, 0), [0; 6]);
        nvme.write(LINEAR_IOSQ_DB, &2u32.to_le_bytes());
        assert_eq!(wait_posted(&rig.memory, 0), (2, 0), "a write goes on");
        if snapshot {
            disk.open();
            nvme.quiesce();
            let saved = nvme.save_state().unwrap();
            drop(nvme);
            let ans = gated_ans(&rig.memory, &rig.line, &disk, &rig.sart);
            nvme = AnsNvme::new(Arc::new(Mutex::new(ans))).unwrap();
            nvme.restore_state(&saved).unwrap();
        }
        nvme.write(LINEAR_IOSQ_DB, &3u32.to_le_bytes());
        disk.open();
        assert_eq!(wait_posted(&rig.memory, 1), (3, 0x06));
        nvme.write(LINEAR_IOSQ_DB, &4u32.to_le_bytes());
        assert_eq!(wait_posted(&rig.memory, 2), (4, 0));
    }
}

/// Bit 30 of dword 12: Force Unit Access.
const FUA: u32 = 1 << 30;

/// A write and a write of zeroes with FUA complete only after a sync that
/// began after their data was written, on an image with a writer and on one
/// without. Reads go on meanwhile, and a plain write starts no sync. Before the
/// fix the bit was ignored: both completed with no sync at all.
#[test]
fn a_write_with_fua_completes_after_a_sync_that_began_after_its_data() {
    for (has_writer, opcode) in [(true, 0x01), (true, 0x08), (false, 0x01), (false, 0x08)] {
        let (rig, disk) = gated_rig_on(64, has_writer);
        let expected = if opcode == 0x01 {
            [0xa5; 4096]
        } else {
            [0; 4096]
        };
        rig.put(DATA, &[0xa5; 4096]);
        rig.stage(1, 1, opcode, 1, (DATA, 0), [0, 0, FUA, 0, 0, 0]);
        rig.stage(1, 2, 0x02, 1, (DATA + 0x1000, 0), [1, 0, 0, 0, 0, 0]);
        rig.stage(1, 3, opcode, 1, (DATA, 0), [2, 0, 0, 0, 0, 0]);
        let mut nvme = AnsNvme::new(Arc::new(Mutex::new(rig.ans))).unwrap();
        nvme.write(LINEAR_IOSQ_DB, &1u32.to_le_bytes());
        nvme.write(LINEAR_IOSQ_DB, &2u32.to_le_bytes());
        assert_eq!(wait_posted(&rig.memory, 0), (2, 0), "the read goes on");
        disk.wait_syncing(1);
        assert_eq!(rig.disk.0.lock().unwrap()[..4096], expected[..]);
        assert_eq!(posted(&rig.memory, 1), None, "the write waits for its sync");
        disk.open();
        assert_eq!(wait_posted(&rig.memory, 1), (1, 0));
        nvme.write(LINEAR_IOSQ_DB, &3u32.to_le_bytes());
        assert_eq!(wait_posted(&rig.memory, 2), (3, 0));
        nvme.quiesce();
        assert_eq!(
            disk.syncs.load(Ordering::SeqCst),
            1,
            "none for a plain write"
        );
    }
}

/// Writes with FUA that return while a sync runs wait for the next one, which
/// they share: the running one began before their data was written.
#[test]
fn writes_with_fua_beside_a_running_sync_share_the_next_one() {
    let (rig, disk) = gated_rig(64);
    rig.put(DATA, &[0xa5; 4096]);
    rig.stage(1, 1, 0x00, 1, (0, 0), [0; 6]);
    rig.stage(1, 2, 0x01, 1, (DATA, 0), [0, 0, FUA, 0, 0, 0]);
    rig.stage(1, 3, 0x01, 1, (DATA, 0), [1, 0, FUA, 0, 0, 0]);
    rig.stage(1, 4, 0x01, 1, (DATA, 0), [2, 0, 0, 0, 0, 0]);
    let mut nvme = AnsNvme::new(Arc::new(Mutex::new(rig.ans))).unwrap();
    for tag in 1u32..=4 {
        nvme.write(LINEAR_IOSQ_DB, &tag.to_le_bytes());
    }
    // The writes run in order, so those with FUA returned before this one.
    assert_eq!(wait_posted(&rig.memory, 0), (4, 0), "a plain write");
    disk.pass(1);
    assert_eq!(wait_posted(&rig.memory, 1), (1, 0), "the flush");
    disk.wait_syncing(2);
    assert_eq!(posted(&rig.memory, 2), None);
    disk.pass(1);
    assert_eq!(wait_posted(&rig.memory, 2), (2, 0));
    assert_eq!(wait_posted(&rig.memory, 3), (3, 0));
    nvme.quiesce();
    assert_eq!(disk.syncs.load(Ordering::SeqCst), 2);
}

/// The sync of a write with FUA fails: the write fails, and so does the next
/// flush, because the sync covered the writes before it too.
#[test]
fn a_failed_sync_of_a_write_with_fua_fails_the_write_and_the_next_flush() {
    let (rig, disk) = gated_rig(64);
    disk.fails_once.store(true, Ordering::SeqCst);
    disk.open();
    rig.stage(1, 1, 0x01, 1, (DATA, 0), [0; 6]);
    rig.stage(1, 2, 0x01, 1, (DATA, 0), [1, 0, FUA, 0, 0, 0]);
    rig.stage(1, 3, 0x01, 1, (DATA, 0), [1, 0, FUA, 0, 0, 0]);
    rig.stage(1, 4, 0x00, 1, (0, 0), [0; 6]);
    rig.stage(1, 5, 0x00, 1, (0, 0), [0; 6]);
    let mut nvme = AnsNvme::new(Arc::new(Mutex::new(rig.ans))).unwrap();
    for (tag, status) in [(1u32, 0), (2, 0x06), (3, 0), (4, 0x06), (5, 0)] {
        nvme.write(LINEAR_IOSQ_DB, &tag.to_le_bytes());
        let index = u64::from(tag) - 1;
        assert_eq!(wait_posted(&rig.memory, index), (tag as u16, status));
    }
}

/// Set Features 06h turns the volatile write cache off: what it holds is synced
/// before the command completes, and then each write is durable before it
/// completes. Before the fix the feature only kept its value.
#[test]
fn with_the_write_cache_off_every_write_completes_after_a_sync() {
    let (rig, disk) = gated_rig(64);
    rig.stage(0, 0, 0x09, 0, (0, 0), [0x06, 0, 0, 0, 0, 0]);
    rig.stage(1, 1, 0x01, 1, (DATA, 0), [0; 6]);
    rig.stage(1, 2, 0x01, 1, (DATA, 0), [0; 6]);
    let memory = rig.memory.clone();
    // The phase bit of the first of the two entries of the admin queue.
    let phase = || {
        let mut byte = [0; 1];
        memory
            .read_slice(&mut byte, GuestAddress(ACQ + 14))
            .unwrap();
        byte[0] & 1
    };
    let before = phase();
    let ans = Arc::new(Mutex::new(rig.ans));
    let mut nvme = AnsNvme::new(ans).unwrap();
    nvme.write(LINEAR_ASQ_DB, &0u32.to_le_bytes());
    disk.wait_syncing(1);
    assert_eq!(phase(), before, "the command waits for the sync");
    disk.pass(1);
    nvme.quiesce();
    assert_ne!(phase(), before);
    nvme.write(LINEAR_IOSQ_DB, &1u32.to_le_bytes());
    disk.wait_syncing(2);
    assert_eq!(posted(&memory, 0), None, "the write waits for the sync");
    disk.open();
    assert_eq!(wait_posted(&memory, 0), (1, 0));
    // On again: a write starts no sync.
    nvme.write(0x1004, &1u32.to_le_bytes());
    memory
        .write_slice(&1u32.to_le_bytes(), GuestAddress(ASQ + 44))
        .unwrap();
    nvme.write(LINEAR_ASQ_DB, &0u32.to_le_bytes());
    nvme.write(LINEAR_IOSQ_DB, &2u32.to_le_bytes());
    assert_eq!(wait_posted(&memory, 1), (2, 0));
    nvme.quiesce();
    assert_eq!(disk.syncs.load(Ordering::SeqCst), 2);
}

/// Card #2865: a snapshot waits for the flush in flight and for the
/// commands behind it, so that the saved state holds none of them.
#[test]
fn a_snapshot_waits_for_the_flush_in_flight_and_the_commands_behind_it() {
    let mut rig = Rig::new();
    let disk = GatedFlushDisk {
        disk: rig.disk.clone(),
        gate: Arc::default(),
        syncs: Arc::default(),
        started: Arc::default(),
        fails_once: Arc::default(),
        has_writer: false,
        held: Arc::default(),
    };
    rig.ans = Ans::new(
        "apple/ans",
        rig.memory.clone(),
        rig.line.clone(),
        Box::new(disk.clone()),
        "vmlab-ans",
        rig.sart.clone(),
    )
    .unwrap();
    rig.boot_as_linux();
    rig.enable_as_linux();
    rig.io_queues(64);
    rig.put(DATA, &[0x3c; 4096]);
    rig.stage(1, 1, 0x00, 1, (0, 0), [0; 6]);
    rig.stage(1, 2, 0x01, 1, (DATA, 0), [2, 0, 0, 0, 0, 0]);

    let ans = Arc::new(Mutex::new(rig.ans));
    let mut nvme = AnsNvme::new(ans.clone()).unwrap();
    nvme.write(LINEAR_IOSQ_DB, &1u32.to_le_bytes());
    nvme.write(LINEAR_IOSQ_DB, &2u32.to_le_bytes());
    let opener = {
        let disk = disk.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(50));
            disk.open();
        })
    };
    nvme.quiesce();
    opener.join().unwrap();
    assert_eq!(posted(&rig.memory, 0), Some((1, 0)));
    assert_eq!(posted(&rig.memory, 1), Some((2, 0)));
    assert_eq!(rig.disk.0.lock().unwrap()[2 * 4096], 0x3c);
    let saved = nvme.save_state().unwrap();
    let state: serde_json::Value = serde_json::from_slice(&saved).unwrap();
    assert_eq!(state["after_flush"], serde_json::json!([]));
}

/// Card #2927: reads that complete while a flush syncs can fill the
/// completion queue. The flush's completion then waits for room. Before the
/// fix it was written over the entry at the head, the queue looked empty,
/// the interrupt fell and every completion in it was lost.
#[test]
fn a_flush_that_ends_with_its_completion_queue_full_waits_for_room() {
    let mut rig = Rig::new();
    let disk = GatedFlushDisk {
        disk: rig.disk.clone(),
        gate: Arc::default(),
        syncs: Arc::default(),
        started: Arc::default(),
        fails_once: Arc::default(),
        has_writer: false,
        held: Arc::default(),
    };
    rig.ans = Ans::new(
        "apple/ans",
        rig.memory.clone(),
        rig.line.clone(),
        Box::new(disk.clone()),
        "vmlab-ans",
        rig.sart.clone(),
    )
    .unwrap();
    rig.boot_as_linux();
    rig.enable_as_linux();
    // A completion queue of four entries holds three.
    rig.io_queues(4);
    rig.stage(1, 0, 0x00, 1, (0, 0), [0; 6]);
    for tag in 1..=3 {
        rig.stage(1, tag, 0x02, 1, (DATA, 0), [0; 6]);
    }
    let ans = Arc::new(Mutex::new(rig.ans));
    let mut nvme = AnsNvme::new(ans.clone()).unwrap();
    for tag in 0u32..=3 {
        nvme.write(LINEAR_IOSQ_DB, &tag.to_le_bytes());
    }
    let wait = |index: u64, phase: bool| {
        let started = std::time::Instant::now();
        loop {
            let mut entry = [0; 16];
            rig.memory
                .read_slice(&mut entry, GuestAddress(IOCQ + index * 16))
                .unwrap();
            if (entry[14] & 1 != 0) == phase {
                return u16::from_le_bytes([entry[12], entry[13]]);
            }
            assert!(
                started.elapsed() < std::time::Duration::from_secs(10),
                "no completion at {index}"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    };
    assert_eq!([wait(0, true), wait(1, true), wait(2, true)], [1, 2, 3]);
    disk.open();
    nvme.quiesce();
    assert_eq!(posted(&rig.memory, 3), None, "no room for the flush");
    assert!(
        rig.line.0.load(Ordering::SeqCst),
        "three completions wait for the guest"
    );
    nvme.write(IO_CQ_HEAD, &3u32.to_le_bytes());
    assert_eq!(wait(3, true), 0, "then the flush");
    nvme.quiesce();
    assert!(rig.line.0.load(Ordering::SeqCst));
}

/// An ANS2 whose flush (tag 0) ended while its completion queue of four
/// entries held the completions of three reads. The sync failed if `fails`,
/// and the next one would work. A write (tag 3) waits behind the flush.
fn flush_ended_without_room(fails: bool) -> (Flushed, AnsNvme) {
    let mut rig = Rig::new();
    let disk = GatedFlushDisk {
        disk: rig.disk.clone(),
        gate: Arc::default(),
        syncs: Arc::default(),
        started: Arc::default(),
        fails_once: Arc::new(AtomicBool::new(fails)),
        has_writer: false,
        held: Arc::default(),
    };
    rig.ans = gated_ans(&rig.memory, &rig.line, &disk, &rig.sart);
    rig.boot_as_linux();
    rig.enable_as_linux();
    rig.io_queues(4);
    rig.stage(1, 0, 0x00, 1, (0, 0), [0; 6]);
    for tag in 1..=2 {
        rig.stage(1, tag, 0x02, 1, (DATA, 0), [0; 6]);
    }
    rig.stage(1, 3, 0x01, 1, (DATA, 0), [0; 6]);
    let mut nvme = AnsNvme::new(Arc::new(Mutex::new(rig.ans))).unwrap();
    // The flush, three reads (tag 1 twice) and the write behind the flush.
    for tag in [0u32, 3, 1, 2, 1] {
        nvme.write(LINEAR_IOSQ_DB, &tag.to_le_bytes());
    }
    nvme.drain();
    disk.open();
    nvme.quiesce();
    assert_eq!(disk.syncs.load(Ordering::SeqCst), 1);
    assert_eq!(posted(&rig.memory, 3), None, "no room for the flush");
    let rig = Flushed {
        memory: rig.memory,
        line: rig.line,
        sart: rig.sart,
        disk,
    };
    (rig, nvme)
}

/// What stays of a [`Rig`] whose controller is behind its worker.
struct Flushed {
    memory: GuestMemory,
    line: Arc<Line>,
    sart: Arc<Mutex<Sart>>,
    disk: GatedFlushDisk,
}

fn gated_ans(
    memory: &GuestMemory,
    line: &Arc<Line>,
    disk: &GatedFlushDisk,
    sart: &Arc<Mutex<Sart>>,
) -> Ans {
    Ans::new(
        "apple/ans",
        memory.clone(),
        line.clone(),
        Box::new(disk.clone()),
        "vmlab-ans",
        sart.clone(),
    )
    .unwrap()
}

/// The guest consumes the three reads. It gets one completion of the flush,
/// with `status`, then the write's, and the disk got one sync.
fn flush_completes_once(rig: &Flushed, nvme: &mut AnsNvme, status: u16) {
    nvme.write(IO_CQ_HEAD, &3u32.to_le_bytes());
    nvme.quiesce();
    assert_eq!(posted(&rig.memory, 3), Some((0, status)), "the flush");
    // The next entry is the first of the second lap, with the phase clear.
    let mut entry = [0; 16];
    rig.memory
        .read_slice(&mut entry, GuestAddress(IOCQ))
        .unwrap();
    assert_eq!(entry[12..16], [3, 0, 0, 0], "then the write");
    rig.memory
        .read_slice(&mut entry, GuestAddress(IOCQ + 16))
        .unwrap();
    assert_eq!(entry[14] & 1, 1, "and nothing after it");
    assert_eq!(rig.disk.syncs.load(Ordering::SeqCst), 1, "one flush");
}

/// Card #2959: a flush that ends with its completion queue full keeps its
/// status. Before the fix it ran again when there was room, and the guest
/// got the status of the second one: a failed flush became a success.
#[test]
fn a_flush_that_waits_for_room_completes_once_with_its_first_status() {
    for (fails, status) in [(false, 0), (true, 0x06)] {
        let (rig, mut nvme) = flush_ended_without_room(fails);
        flush_completes_once(&rig, &mut nvme, status);
    }
}

/// Card #2959: the status of such a flush is in a snapshot.
#[test]
fn a_snapshot_keeps_the_status_of_a_flush_that_waits_for_room() {
    let (rig, nvme) = flush_ended_without_room(true);
    let saved = nvme.save_state().unwrap();
    drop(nvme);
    let ans = gated_ans(&rig.memory, &rig.line, &rig.disk, &rig.sart);
    let mut nvme = AnsNvme::new(Arc::new(Mutex::new(ans))).unwrap();
    nvme.restore_state(&saved).unwrap();
    flush_completes_once(&rig, &mut nvme, 0x06);

    let mut state: serde_json::Value = serde_json::from_slice(&saved).unwrap();
    // A state from before card #2996 has the one flush in a field of its own.
    let ended = state["ended"][0].take();
    state["ended"] = serde_json::json!([]);
    state["ended_flush"] = ended;
    let old: State = serde_json::from_value(state.clone()).unwrap();
    assert_eq!(old.ended_flush.map(|e| (e.cid, e.status)), Some((0, 0x06)));
    state["ended_flush"]["sqid"] = 2.into();
    let state = serde_json::to_vec(&state).unwrap();
    assert!(nvme.restore_state(&state).is_err(), "a queue past 1");
}

/// Card #2927: a write and a read of 129 blocks of 4096 bytes (516 KiB), as
/// the driver of macOS sends them (the count is from the recorder's line of
/// a boot), and of 256 blocks, the limit that identify controller gives.
/// Before the fix the controller refused all of them with Invalid Field.
#[test]
fn a_transfer_of_up_to_one_mebibyte_runs_and_a_larger_one_is_refused() {
    let mut rig = Rig::new();
    let disk = MemoryDisk(Arc::new(StdMutex::new(vec![0; 4 << 20])));
    rig.ans = Rig::ans(&rig.memory, &rig.line, &disk, &rig.sart);
    rig.boot_as_linux();
    rig.enable_as_linux();
    rig.io_queues(64);
    rig.submit(0, 0, 0x06, 0, (DATA, 0), [1, 0, 0, 0, 0, 0]);
    assert_eq!(rig.complete(0, 2), Some((0, 0)));
    assert_eq!(rig.get(DATA + 77, 1), [8], "MDTS");

    // The pages of the data, from 8 MiB on, and their list.
    let source = RAM + (8 << 20);
    let target = RAM + (12 << 20);
    let bytes: Vec<u8> = (0..1usize << 20).map(|at| (at / 4096 + at) as u8).collect();
    rig.put(source, &bytes);
    let list = |rig: &Rig, base: u64| {
        for page in 1..257u64 {
            rig.put(LIST + 8 * (page - 1), &(base + page * 4096).to_le_bytes());
        }
    };
    for blocks in [129u32, 256] {
        let len = blocks as usize * 4096;
        list(&rig, source);
        rig.submit(1, 1, 0x01, 1, (source, LIST), [0, 0, blocks - 1, 0, 0, 0]);
        assert_eq!(rig.complete(1, 64), Some((1, 0)), "a write of {blocks}");
        assert_eq!(disk.0.lock().unwrap()[..len], bytes[..len]);
        list(&rig, target);
        rig.submit(1, 2, 0x02, 1, (target, LIST), [0, 0, blocks - 1, 0, 0, 0]);
        assert_eq!(rig.complete(1, 64), Some((2, 0)), "a read of {blocks}");
        assert_eq!(rig.get(target, len), bytes[..len]);
    }
    rig.submit(1, 3, 0x01, 1, (source, LIST), [0, 0, 256, 0, 0, 0]);
    assert_eq!(rig.complete(1, 64), Some((3, 0x4002)), "257 blocks");
}

/// Card #2927: the recorder tells a command that runs from one whose
/// completion the guest has not consumed, and keeps the finished ones.
#[test]
fn the_recorder_names_where_a_command_waits() {
    let mut rig = Rig::new();
    let recorder = recorder::Recorder::new(true);
    rig.ans = Rig::ans(&rig.memory, &rig.line, &rig.disk, &rig.sart)
        .with_recorder(Some(recorder.clone()));
    rig.boot_as_linux();
    rig.enable_as_linux();
    rig.io_queues(64);
    rig.stage(1, 3, 0x02, 1, (DATA, 0), [0; 6]);

    let ans = Arc::new(Mutex::new(rig.ans));
    let mut nvme = AnsNvme::new(ans.clone()).unwrap();
    let disk = rig.disk.0.lock().unwrap();
    nvme.write(LINEAR_IOSQ_DB, &3u32.to_le_bytes());
    while recorder.summary().running.0 == 0 {
        std::thread::yield_now();
    }
    let summary = recorder.summary();
    assert_eq!(
        (summary.queued.0, summary.running.0, summary.posted.0),
        (0, 1, 0)
    );
    assert_eq!(summary.line_high, None);
    drop(disk);

    nvme.quiesce();
    let summary = recorder.summary();
    assert_eq!(
        (summary.queued.0, summary.running.0, summary.posted.0),
        (0, 0, 1)
    );
    assert!(summary.line_high.is_some());
    nvme.write(IO_CQ_HEAD, &1u32.to_le_bytes());
    let summary = recorder.summary();
    assert_eq!((summary.posted.0, summary.line_high), (0, None));
    let ring = recorder.ring();
    let [entry] = ring.as_slice() else {
        panic!("{ring:?}");
    };
    assert_eq!((entry.qid, entry.tag, entry.opcode), (1, 3, Some(0x02)));
    assert!(Some(entry.submit) <= entry.start && entry.start <= entry.completion);
    assert!(entry.completion <= entry.interrupt && entry.interrupt <= entry.consumed);
}

/// Card #2996: the recorder counts the flushes, those that came while
/// another was open, the syncs, and what ran beside a flush.
#[test]
fn the_recorder_counts_the_flushes_and_what_runs_beside_them() {
    let (mut rig, disk) = gated_rig(64);
    let recorder = recorder::Recorder::new(true);
    rig.ans = rig.ans.with_recorder(Some(recorder.clone()));
    for tag in 1..=3 {
        rig.stage(1, tag, 0x00, 1, (0, 0), [0; 6]);
    }
    rig.stage(1, 4, 0x01, 1, (DATA, 0), [0; 6]);
    rig.stage(1, 5, 0x02, 1, (DATA, 0), [0; 6]);
    let mut nvme = AnsNvme::new(Arc::new(Mutex::new(rig.ans))).unwrap();
    for tag in [1u32, 4, 5, 2, 3] {
        nvme.write(LINEAR_IOSQ_DB, &tag.to_le_bytes());
    }
    // The write and the read completed.
    wait_posted(&rig.memory, 1);
    // The worker posts an entry and then tells the recorder, which no guest
    // sees. The drain waits for the end of both, and for the last doorbells.
    nvme.drain();
    let flushes = recorder.summary().flushes;
    assert_eq!((flushes.count, flushes.behind, flushes.syncs), (3, 2, 0));
    assert_eq!((flushes.reads.0, flushes.writes.0), (1, 1));
    assert_eq!(flushes.time, std::time::Duration::ZERO);
    disk.open();
    nvme.quiesce();
    let flushes = recorder.summary().flushes;
    assert_eq!((flushes.count, flushes.behind, flushes.syncs), (3, 2, 2));
    assert!(flushes.longest > std::time::Duration::ZERO && flushes.longest <= flushes.time);
}

/// Card #3047: the log names a command that is open for 20 s one time, with
/// what it waits for. The recorder of before was off, and had no such line.
#[test]
fn the_recorder_names_a_command_that_is_open_for_20_s_once() {
    let (mut rig, disk) = gated_rig(64);
    let recorder = recorder::Recorder::new(false);
    rig.ans = rig.ans.with_recorder(Some(recorder.clone()));
    rig.stage(1, 1, 0x00, 1, (0, 0), [0; 6]);
    rig.stage(1, 2, 0x02, 1, (DATA, 0), [0; 6]);
    let mut nvme = AnsNvme::new(Arc::new(Mutex::new(rig.ans))).unwrap();
    for tag in 1u32..=2 {
        nvme.write(LINEAR_IOSQ_DB, &tag.to_le_bytes());
    }
    wait_posted(&rig.memory, 0);
    nvme.drain();
    // The sync thread tells the recorder just before entering the job.
    // Draining the controller alone does not wait for that thread to run.
    disk.wait_syncing(1);
    let second = std::time::Duration::from_secs(1);
    assert_eq!(recorder.stuck(19 * second), None);
    let line = recorder.stuck(25 * second).expect("both are open");
    for part in [
        "A sync of the image runs for 2",
        "The interrupt line is high",
        "tag 1 opcode 0x00 for 2",
        "runs on the disk image; ",
        "tag 2 opcode 0x02 for 2",
        "not taken by the guest",
    ] {
        assert!(line.contains(part), "{part}: {line}");
    }
    assert_eq!(recorder.stuck(60 * second), None, "it is named once");
    disk.open();
    nvme.quiesce();
    nvme.write(IO_CQ_HEAD, &2u32.to_le_bytes());
    assert_eq!(recorder.ring().len(), 2);
    // A doorbell of no command is not open.
    nvme.write(LINEAR_IOSQ_DB, &200u32.to_le_bytes());
    nvme.drain();
    assert_eq!(recorder.stuck(120 * second), None);
}

/// Card #3047: the commands from before a restored snapshot are not open.
#[test]
fn the_recorder_forgets_the_open_commands_when_a_snapshot_is_restored() {
    let (mut rig, disk) = gated_rig(64);
    disk.open();
    let recorder = recorder::Recorder::new(false);
    rig.ans = rig.ans.with_recorder(Some(recorder.clone()));
    rig.stage(1, 1, 0x02, 1, (DATA, 0), [0; 6]);
    let mut nvme = AnsNvme::new(Arc::new(Mutex::new(rig.ans))).unwrap();
    let saved = nvme.save_state().unwrap();
    nvme.write(LINEAR_IOSQ_DB, &1u32.to_le_bytes());
    nvme.drain();
    assert_eq!(recorder.summary().posted.0, 1);
    nvme.restore_state(&saved).unwrap();
    assert_eq!(recorder.summary().posted.0, 0);
    assert_eq!(recorder.stuck(recorder::STUCK * 2), None);
}

#[test]
fn acknowledging_a_completion_lowers_the_irq_while_backing_io_is_blocked() {
    let mut rig = Rig::new();
    rig.boot_as_linux();
    rig.enable_as_linux();
    rig.io_queues(64);
    // Prepare tag 3 for reuse, then leave the next I/O and admin
    // completions pending on the shared interrupt line.
    rig.submit(1, 3, 0x02, 1, (DATA, 0), [0; 6]);
    assert_eq!(rig.complete(1, 64), Some((3, 0)));
    rig.submit(1, 4, 0x02, 1, (DATA, 0), [0; 6]);
    rig.submit(0, 0, 0x06, 0, (DATA, 0), [1, 0, 0, 0, 0, 0]);
    assert!(rig.line.0.load(Ordering::SeqCst));

    let ans = Arc::new(Mutex::new(rig.ans));
    let mut nvme = AnsNvme::new(ans.clone()).unwrap();
    let disk = rig.disk.0.lock().unwrap();
    nvme.write(LINEAR_IOSQ_DB, &3u32.to_le_bytes());
    // The worker holds Ans as it waits for this disk lock.
    while ans.try_lock().is_some() {
        std::thread::yield_now();
    }
    nvme.write(IO_CQ_HEAD, &2u32.to_le_bytes());
    assert!(
        rig.line.0.load(Ordering::SeqCst),
        "admin completion pending"
    );
    nvme.write(ADMIN_CQ_HEAD, &1u32.to_le_bytes());
    assert!(
        !rig.line.0.load(Ordering::SeqCst),
        "both queues acknowledged"
    );
    drop(disk);

    nvme.quiesce();
    assert!(rig.line.0.load(Ordering::SeqCst), "new I/O completion");
    nvme.write(IO_CQ_HEAD, &3u32.to_le_bytes());
    assert!(!rig.line.0.load(Ordering::SeqCst));
}

/// Card #3655: macOS 27 uses these words beside its commands, and an access
/// waited for the disk with the doorbells of the other CPUs behind it.
#[test]
fn a_stored_word_does_not_wait_for_backing_io() {
    const WORD: u64 = 0x2_8000;
    let mut rig = Rig::new();
    rig.boot_as_linux();
    rig.enable_as_linux();
    rig.io_queues(64);
    rig.submit(1, 3, 0x02, 1, (DATA, 0), [0; 6]);
    assert_eq!(rig.complete(1, 64), Some((3, 0)));

    let ans = Arc::new(Mutex::new(rig.ans));
    let mut nvme = AnsNvme::new(ans.clone()).unwrap();
    let disk = rig.disk.0.lock().unwrap();
    nvme.write(LINEAR_IOSQ_DB, &3u32.to_le_bytes());
    // The worker holds Ans as it waits for this disk lock.
    while ans.try_lock().is_some() {
        std::thread::yield_now();
    }
    let (done, over) = std::sync::mpsc::channel();
    let cpu = std::thread::spawn(move || {
        nvme.write(WORD, &7u32.to_le_bytes());
        nvme.write(WORD + 8, &(9u64 << 32 | 8).to_le_bytes());
        let mut one = [0; 4];
        nvme.read(WORD + 12, &mut one);
        let mut two = [0; 8];
        nvme.read(WORD, &mut two);
        done.send((u32::from_le_bytes(one), u64::from_le_bytes(two)))
            .unwrap();
        nvme
    });
    let read = over.recv_timeout(std::time::Duration::from_secs(10));
    drop(disk);
    let mut nvme = cpu.join().unwrap();
    assert_eq!(read, Ok((9, 7)), "the access waited for the disk");

    // A snapshot keeps the words, and a reset clears them.
    let state = nvme.save_state().unwrap();
    nvme.reset().unwrap();
    let mut word = [0xff; 4];
    nvme.read(WORD, &mut word);
    assert_eq!(word, [0; 4]);
    nvme.restore_state(&state).unwrap();
    nvme.read(WORD + 8, &mut word);
    assert_eq!(word, 8u32.to_le_bytes());
}

/// Card #2923: macOS masks and unmasks the interrupt around its handler,
/// and the write waited for the disk with every other access behind it.
#[test]
fn masking_the_interrupt_takes_effect_while_backing_io_is_blocked() {
    let mut rig = Rig::new();
    rig.boot_as_linux();
    rig.enable_as_linux();
    rig.io_queues(64);
    rig.submit(1, 3, 0x02, 1, (DATA, 0), [0; 6]);
    assert_eq!(rig.complete(1, 64), Some((3, 0)));
    // A completion that the host has not consumed.
    rig.submit(1, 4, 0x02, 1, (DATA, 0), [0; 6]);
    assert!(rig.line.0.load(Ordering::SeqCst));

    let ans = Arc::new(Mutex::new(rig.ans));
    let mut nvme = AnsNvme::new(ans.clone()).unwrap();
    let disk = rig.disk.0.lock().unwrap();
    nvme.write(LINEAR_IOSQ_DB, &3u32.to_le_bytes());
    // The worker holds Ans as it waits for this disk lock.
    while ans.try_lock().is_some() {
        std::thread::yield_now();
    }
    nvme.write(INTMS, &1u32.to_le_bytes());
    assert!(!rig.line.0.load(Ordering::SeqCst), "masked");
    nvme.write(INTMC, &1u32.to_le_bytes());
    assert!(rig.line.0.load(Ordering::SeqCst), "unmasked");
    nvme.write(INTMS, &1u32.to_le_bytes());
    drop(disk);

    // The completion of the blocked read leaves the mask as it is.
    nvme.quiesce();
    assert!(!rig.line.0.load(Ordering::SeqCst), "still masked");
    for offset in [INTMS, INTMC] {
        let mut mask = [0; 4];
        nvme.read(offset, &mut mask);
        assert_eq!(u32::from_le_bytes(mask), 1);
    }
    nvme.write(INTMC, &1u32.to_le_bytes());
    assert!(rig.line.0.load(Ordering::SeqCst));
}

#[test]
fn linux_boots_the_coprocessor_and_the_boot_status_says_so() {
    let mut rig = Rig::new();
    assert_eq!(rig.reg(BOOT_STATUS), 0, "not before the boot");
    rig.boot_as_linux();
    // The entry of the system log is in the buffer that the SART allows.
    let entry = rig.get(SYSLOG + 0x20, 32);
    assert!(
        entry.starts_with(b"the NVMe coprocessor is on (1)"),
        "{entry:?}"
    );
    // apple_rtkit_shutdown: the AP quiesced, the IOP asleep.
    rig.mgmt(MGMT_SET_AP_PWR_STATE, u64::from(PWR_QUIESCED));
    rig.mgmt(MGMT_SET_IOP_PWR_STATE, u64::from(PWR_SLEEP));
    assert_eq!(rig.poll().len(), 2);
    assert_eq!(rig.reg(BOOT_STATUS), 0, "asleep");
}

#[test]
fn u_boot_boots_the_coprocessor_without_its_system_log() {
    let mut rig = Rig::new();
    // apple_nvme_probe: CPU_CTRL with RUN, then apple_rtkit_boot: the IOP's
    // ON before the hello, which only the end of the boot answers.
    rig.asc_write(CPU_CTRL, u64::from(CPU_CTRL_START));
    rig.mgmt(MGMT_SET_IOP_PWR_STATE, u64::from(PWR_ON));
    assert_eq!(
        rig.poll(),
        [(EP_MGMT, with_kind(MGMT_HELLO, 11 | 12 << 16))]
    );
    rig.mgmt(MGMT_HELLO_REPLY, 12 | 12 << 16);
    assert_eq!(rig.poll().len(), 1, "the map");
    rig.mgmt(MGMT_EPMAP, EPMAP_LAST);
    // U-Boot starts every endpoint but the system log, the debug and the
    // trace endpoints.
    rig.mgmt(MGMT_STARTEP, u64::from(EP_CRASHLOG) << 32 | STARTEP_FLAG);
    rig.mgmt(MGMT_STARTEP, u64::from(EP_IOREPORT) << 32 | STARTEP_FLAG);
    assert_eq!(
        rig.poll(),
        [
            (EP_CRASHLOG, with_kind(CRASHLOG_CRASH, BUFFER_PAGES << 44)),
            (EP_IOREPORT, with_kind(BUFFER_REQUEST, BUFFER_PAGES << 44)),
        ]
    );
    assert_eq!(rig.reg(BOOT_STATUS), 0);
    rig.allow(0, CRASHLOG, 0x1000);
    rig.send(
        EP_CRASHLOG,
        with_kind(BUFFER_REQUEST, BUFFER_PAGES << 44 | CRASHLOG),
    );
    assert!(rig.poll().is_empty(), "the I/O report has no buffer yet");
    rig.allow(1, IOREPORT, 0x1000);
    rig.send(
        EP_IOREPORT,
        with_kind(BUFFER_REQUEST, BUFFER_PAGES << 44 | IOREPORT),
    );
    assert_eq!(
        rig.poll(),
        [(
            EP_MGMT,
            with_kind(MGMT_SET_IOP_PWR_STATE_ACK, u64::from(PWR_ON))
        )]
    );
    assert_eq!(rig.reg(BOOT_STATUS), BOOT_STATUS_OK);
    // nvme_apple's own registers before nvme_init, and the TCB array of the
    // admin queue written before the controller is enabled.
    rig.set(LINEAR_SQ_CTRL, LINEAR_SQ_EN);
    rig.set(MODESEL, 0);
    rig.set(NVMMU_NUM_TCBS, 0x4000 / 0x80 - 1);
    rig.set64(NVMMU_ASQ_TCB_BASE, ATCB);
    assert_eq!(rig.reg(NVMMU_ASQ_TCB_BASE), ATCB as u32);
    assert_eq!(rig.reg(NVMMU_ASQ_TCB_BASE + 4), (ATCB >> 32) as u32);
    // The AP's shutdown: quiesced first, then the IOP's SLEEP.
    rig.mgmt(MGMT_SET_AP_PWR_STATE, u64::from(PWR_QUIESCED));
    rig.mgmt(MGMT_SET_IOP_PWR_STATE, u64::from(PWR_SLEEP));
    assert_eq!(
        rig.poll().last(),
        Some(&(
            EP_MGMT,
            with_kind(MGMT_SET_IOP_PWR_STATE_ACK, u64::from(PWR_SLEEP))
        ))
    );
}

#[test]
fn the_coprocessor_writes_no_system_log_outside_the_sart() {
    let mut rig = Rig::new();
    rig.asc_write(CPU_CTRL, u64::from(CPU_CTRL_START));
    rig.poll();
    rig.mgmt(MGMT_HELLO_REPLY, 12 | 12 << 16);
    rig.poll();
    rig.mgmt(MGMT_EPMAP, EPMAP_LAST);
    for ep in [EP_CRASHLOG, EP_SYSLOG, EP_IOREPORT] {
        rig.mgmt(MGMT_STARTEP, u64::from(ep) << 32 | STARTEP_FLAG);
    }
    rig.poll();
    // Only the crash log's and the I/O report's buffers are allowed.
    rig.allow(0, CRASHLOG, 0x1000);
    rig.allow(1, IOREPORT, 0x1000);
    for (ep, iova) in [
        (EP_CRASHLOG, CRASHLOG),
        (EP_SYSLOG, SYSLOG),
        (EP_IOREPORT, IOREPORT),
    ] {
        rig.send(ep, with_kind(BUFFER_REQUEST, BUFFER_PAGES << 44 | iova));
    }
    rig.poll();
    rig.mgmt(MGMT_SET_AP_PWR_STATE, u64::from(PWR_ON));
    assert_eq!(
        rig.poll(),
        [(EP_MGMT, with_kind(MGMT_SET_AP_PWR_STATE, u64::from(PWR_ON)))],
        "no entry announced"
    );
    assert!(
        rig.get(SYSLOG, 0xa0).iter().all(|b| *b == 0),
        "nothing written"
    );
}

#[test]
fn cc_en_before_the_boot_is_dropped() {
    let mut rig = Rig::new();
    rig.set(0x24, 1 | 1 << 16);
    rig.set64(0x28, ASQ);
    rig.set64(0x30, ACQ);
    rig.set(0x14, 0x0046_0001);
    assert_eq!(rig.reg(0x14) & 1, 0);
    assert_eq!(rig.reg(0x1c) & 1, 0, "CSTS.RDY stays clear");
}

/// Card #2782, stop S5: what Apple's driver of the ANS2 asks before it
/// reads the disk, in the order that it sent them to our model. The count
/// of namespaces fits one byte, each namespace has a size, and its vendor commands complete: the tunnel command 0xd8
/// (with it the driver sends the time), 0xc2, and set features 0xc3.
#[test]
fn the_driver_of_macos_counts_the_namespaces_and_its_vendor_commands_complete() {
    let mut rig = Rig::new();
    rig.boot_as_linux();
    rig.enable_as_linux();
    let admin = |rig: &mut Rig, opcode: u8, nsid: u32, cdw: [u32; 6]| {
        rig.put(DATA, &[0xa5; 4096]);
        rig.submit(0, 0, opcode, nsid, (DATA, 0), cdw);
        rig.complete(0, 2).map(|(_, status)| status)
    };
    assert_eq!(admin(&mut rig, 0x06, 0, [1, 0, 0, 0, 0, 0]), Some(0));
    let count = u32::from_le_bytes(rig.get(DATA + 516, 4).try_into().unwrap());
    assert_eq!(count, NAMESPACES);
    assert!(count <= 0xff, "256 reads as no namespace");
    assert_eq!(admin(&mut rig, 0x06, 1, [0; 6]), Some(0));
    assert_ne!(rig.get(DATA, 8), [0; 8], "namespace 1 has a size");
    for nsid in 2..=NAMESPACES {
        assert_eq!(admin(&mut rig, 0x06, nsid, [0; 6]), Some(0));
        assert_ne!(rig.get(DATA, 8), [0; 8], "namespace {nsid} (card #3104)");
    }
    assert_ne!(admin(&mut rig, 0x06, NAMESPACES + 1, [0; 6]), Some(0));
    for opcode in crate::nvme::APPLE_ADMIN {
        assert_eq!(admin(&mut rig, opcode, 0, [1, 0, 8, 0, 0, 0]), Some(0));
        assert_eq!(rig.get(DATA, 4096), [0xa5; 4096], "{opcode:#x} writes none");
    }
    let feature = crate::nvme::APPLE_FEATURE;
    assert_eq!(admin(&mut rig, 0x09, 0, [feature, 0, 0, 0, 0, 0]), Some(0));
    // Another vendor opcode and another vendor feature stay refused.
    assert_ne!(admin(&mut rig, 0xc3, 0, [0; 6]), Some(0));
    assert_ne!(admin(&mut rig, 0x09, 0, [0xc4, 0, 0, 0, 0, 0]), Some(0));
}

fn io(rig: &mut Rig, nsid: u32, opcode: u8, slba: u64, count: u32) -> u16 {
    let cdw = [slba as u32, 0, count - 1, 0, 0, 0];
    rig.submit(1, 3, opcode, nsid, (DATA, DATA + 0x1000), cdw);
    let (tag, status) = rig.complete(1, 64).expect("a completion at once");
    assert_eq!(tag, 3);
    status
}

/// Card #3104, stop G660: macOS waits for the service of namespace 2, the
/// panic log, at each start, and gets it when identify gives namespaces 2
/// and 3 a size. What the kernel writes there in a panic is there after the reset,
/// and it is not on the disk.
#[test]
fn namespaces_2_and_3_keep_their_content_over_a_reset_and_a_snapshot() {
    use crate::nvme::m1_store::{EAN, NAND_GB, PANIC_LOG, TYPE, blocks};
    let mut rig = Rig::new();
    rig.boot_as_linux();
    rig.enable_as_linux();
    for (nsid, mib) in [(PANIC_LOG, 3), (EAN, 128)] {
        rig.submit(0, 0, 0x06, nsid, (DATA, 0), [0; 6]);
        assert_eq!(rig.complete(0, 2), Some((0, 0)));
        let id = rig.get(DATA, 256);
        assert_eq!(id[..8], (mib * 256u64).to_le_bytes(), "namespace {nsid}");
        let format = 0x80 + 4 * usize::from(id[26]);
        assert_eq!(id[format..format + 3], [0, 0, 12], "blocks of 4096 bytes");
        assert_eq!(id[48..64], (u128::from(mib) << 20).to_le_bytes(), "NVMCAP");
    }
    rig.submit(0, 0, 0x06, 0, (DATA, 0), [1, 0, 0, 0, 0, 0]);
    assert_eq!(rig.complete(0, 2), Some((0, 0)));
    let total = DISK_BYTES as u128 + (131 << 20);
    assert_eq!(rig.get(DATA + 280, 16), total.to_le_bytes(), "TNVMCAP");
    // The vendor fields that the driver wants (measured, G660): 0.13 GB
    // count as 1, and the types are those that the machine was given.
    assert_eq!(rig.get(DATA + NAND_GB as u64, 2), [1, 0]);
    rig.ans = rig.ans.with_namespace_types(vec![(1, 7), (EAN, 9)]);
    for (nsid, kind) in [(1, 7), (PANIC_LOG, 0), (EAN, 9u32)] {
        rig.submit(0, 0, 0x06, nsid, (DATA, 0), [0; 6]);
        assert_eq!(rig.complete(0, 2), Some((0, 0)));
        assert_eq!(rig.get(DATA + TYPE as u64, 4), kind.to_le_bytes());
    }
    // The list of the active namespaces after a number.
    for (after, list) in [(0, [1, 2, 3]), (1, [2, 3, 0]), (3, [0; 3])] {
        rig.submit(0, 0, 0x06, after, (DATA, 0), [2, 0, 0, 0, 0, 0]);
        assert_eq!(rig.complete(0, 2), Some((0, 0)));
        let got = rig.get(DATA, 12);
        assert_eq!(got, list.map(u32::to_le_bytes).concat(), "after {after}");
    }
    rig.io_queues(64);
    let disk = rig.disk.0.lock().unwrap().clone();

    let end = blocks(PANIC_LOG).unwrap();
    // Zeros at first, then what was written, whatever a flush does.
    rig.put(DATA, &[0xa5; 0x2000]);
    assert_eq!(io(&mut rig, PANIC_LOG, 0x02, end - 2, 2), 0);
    assert_eq!(rig.get(DATA, 0x2000), [0; 0x2000]);
    rig.put(DATA, &[0x5a; 0x2000]);
    assert_eq!(io(&mut rig, PANIC_LOG, 0x01, 1, 2), 0);
    assert_eq!(io(&mut rig, EAN, 0x02, 1, 2), 0);
    assert_eq!(rig.get(DATA, 0x2000), [0; 0x2000], "the other namespace");
    assert_eq!(io(&mut rig, PANIC_LOG, 0x00, 0, 1), 0);
    assert_eq!(
        *rig.disk.0.lock().unwrap(),
        disk,
        "namespace 1 is untouched"
    );
    for (opcode, slba, count) in [(0x01, end, 1), (0x02, end - 1, 2), (0x08, end, 1)] {
        assert_ne!(
            io(&mut rig, PANIC_LOG, opcode, slba, count),
            0,
            "{opcode:#x} past the end"
        );
    }

    rig.put(DATA, &[0xe3; 0x1000]);
    assert_eq!(io(&mut rig, EAN, 0x01, 1, 1), 0);
    let saved = rig.ans.save_state().unwrap();
    let saved_cq = rig.cq;
    assert_eq!(io(&mut rig, PANIC_LOG, 0x08, 1, 1), 0);
    assert_eq!(io(&mut rig, PANIC_LOG, 0x02, 1, 2), 0);
    assert_eq!(rig.get(DATA, 0x1000), [0; 0x1000]);
    assert_eq!(rig.get(DATA + 0x1000, 0x1000), [0x5a; 0x1000]);
    rig.ans.nvme.reset().unwrap();
    rig.cq = [(0, true); 2];
    rig.put(ACQ, &[0; 0x20]);
    rig.put(IOCQ, &[0; 0x400]);
    rig.enable_as_linux();
    rig.io_queues(64);
    assert_eq!(io(&mut rig, PANIC_LOG, 0x02, 1, 2), 0);
    assert_eq!(rig.get(DATA, 0x1000), [0; 0x1000]);
    assert_eq!(
        rig.get(DATA + 0x1000, 0x1000),
        [0x5a; 0x1000],
        "after a reset"
    );

    // What the guest deallocates is gone. Without the attribute nothing is.
    let mut range = [0; 16];
    range[4..8].copy_from_slice(&1u32.to_le_bytes());
    range[8..16].copy_from_slice(&2u64.to_le_bytes());
    for (attributes, left) in [(0, 0x5a), (4, 0)] {
        rig.put(DATA, &range);
        let cdw = [0, attributes, 0, 0, 0, 0];
        rig.submit(1, 3, 0x09, PANIC_LOG, (DATA, 0), cdw);
        assert_eq!(rig.complete(1, 64), Some((3, 0)));
        assert_eq!(io(&mut rig, PANIC_LOG, 0x02, 2, 1), 0);
        assert_eq!(rig.get(DATA, 0x1000), [left; 0x1000]);
    }

    rig.ans = Rig::ans(&rig.memory, &rig.line, &rig.disk, &rig.sart);
    rig.ans.restore_state(&saved).unwrap();
    rig.cq = saved_cq;
    rig.put(DATA, &[0; 0x2000]);
    assert_eq!(io(&mut rig, PANIC_LOG, 0x02, 1, 2), 0);
    assert_eq!(rig.get(DATA, 0x2000), [0x5a; 0x2000]);
    assert_eq!(io(&mut rig, EAN, 0x02, 1, 2), 0);
    assert_eq!(rig.get(DATA, 0x1000), [0xe3; 0x1000]);
    assert_eq!(rig.get(DATA + 0x1000, 0x1000), [0; 0x1000]);
}

#[test]
fn the_ans_snapshot_grows_by_the_raw_blocks_and_their_addresses() {
    use crate::nvme::m1_store::{BLOCK, EAN, PANIC_LOG};

    let mut rig = Rig::new();
    rig.boot_as_linux();
    rig.enable_as_linux();
    rig.io_queues(64);
    let empty = rig.ans.save_state().unwrap().len();
    rig.put(DATA, &[0xff; 2 * BLOCK]);
    for nsid in [PANIC_LOG, EAN] {
        for slba in (0..16).step_by(2) {
            assert_eq!(io(&mut rig, nsid, 0x01, slba, 2), 0);
        }
    }
    let saved = rig.ans.save_state().unwrap();
    let growth = saved.len() - empty;
    assert!((32 * BLOCK..=32 * (BLOCK + 8) + 128).contains(&growth));
    assert!(rig.ans.restore_state(&saved[..saved.len() - 1]).is_err());
}

#[test]
fn a_legacy_json_snapshot_restores_written_namespace_blocks() {
    use crate::nvme::m1_store::{BLOCK, EAN, PANIC_LOG};

    let mut rig = Rig::new();
    rig.boot_as_linux();
    rig.enable_as_linux();
    rig.io_queues(64);
    // Build the old JSON section with two literal sparse records after NVM1.
    let mut nvme = rig.ans.nvme.save_state().unwrap();
    for (nsid, byte) in [(PANIC_LOG, 0x82), (EAN, 0x93)] {
        nvme.extend(nsid.to_le_bytes());
        nvme.extend(7u32.to_le_bytes());
        nvme.extend([byte; BLOCK]);
    }
    let old = serde_json::json!({
        "asc": rig.ans.asc.save_state().unwrap(),
        "nvme": nvme,
        "registers": rig.ans.registers,
        "held": [],
        "after_flush": [],
        "ended": [],
        "sync_lost": false,
    });
    let saved = serde_json::to_vec(&old).unwrap();
    rig.ans.restore_state(&saved).unwrap();
    for (nsid, byte) in [(PANIC_LOG, 0x82), (EAN, 0x93)] {
        assert_eq!(io(&mut rig, nsid, 0x02, 7, 1), 0);
        assert_eq!(rig.get(DATA, BLOCK), [byte; BLOCK]);
    }
}

#[test]
fn linux_identifies_the_controller_and_reads_and_writes_through_the_linear_queues() {
    let mut rig = Rig::new();
    rig.boot_as_linux();
    rig.enable_as_linux();
    // Identify controller, tag 0 on the admin queue.
    rig.submit(0, 0, 0x06, 0, (DATA, 0), [1, 0, 0, 0, 0, 0]);
    assert!(rig.line.0.load(Ordering::SeqCst), "the interrupt");
    assert_eq!(rig.complete(0, 2), Some((0, 0)));
    assert!(!rig.line.0.load(Ordering::SeqCst), "consumed");
    let id = rig.get(DATA, 64);
    assert_eq!(u16::from_le_bytes([id[0], id[1]]), VENDOR);
    assert_eq!(&id[4..13], b"vmlab-ans");
    assert!(id[24..64].starts_with(MODEL.as_bytes()));
    let oaes = u32::from_le_bytes(rig.get(DATA + 92, 4).try_into().unwrap());
    assert_eq!(oaes, 0, "no asynchronous event notices");
    rig.io_queues(64);
    // A write of 12 KiB (three blocks of 4096 bytes, card Z16) at LBA 8
    // over a PRP list, tag 2; a read back into other pages, tag 63.
    let data: Vec<u8> = (0..12288).map(|i| (i * 7 % 251) as u8).collect();
    rig.put(DATA, &data);
    rig.put(
        LIST,
        &[(DATA + 0x1000).to_le_bytes(), (DATA + 0x2000).to_le_bytes()].concat(),
    );
    rig.submit(1, 2, 0x01, 1, (DATA, LIST), [8, 0, 2, 0, 0, 0]);
    assert_eq!(rig.complete(1, 64), Some((2, 0)));
    assert_eq!(
        &rig.disk.0.lock().unwrap()[8 * 4096..8 * 4096 + 12288],
        &data[..]
    );
    rig.put(
        LIST,
        &[(DATA + 0x5000).to_le_bytes(), (DATA + 0x6000).to_le_bytes()].concat(),
    );
    rig.submit(1, 63, 0x02, 1, (DATA + 0x4000, LIST), [8, 0, 2, 0, 0, 0]);
    assert_eq!(rig.complete(1, 64), Some((63, 0)));
    assert_eq!(rig.get(DATA + 0x4000, 12288), data);
    // A flush, with the PRPs that Linux leaves at zero now allowed.
    rig.submit(1, 3, 0x00, 1, (0, 0), [0; 6]);
    assert_eq!(rig.complete(1, 64), Some((3, 0)));
}

#[test]
fn the_nvmmu_refuses_a_tag_without_its_tcb_and_a_null_prp_under_the_chicken_bit() {
    let mut rig = Rig::new();
    rig.boot_as_linux();
    rig.enable_as_linux();
    rig.io_queues(64);
    // A TCB whose opcode is 0, as m1n1 writes it for every command (card
    // Z16): the read runs with the TCB's PRPs.
    rig.submit(1, 4, 0x02, 1, (DATA, 0), [0, 0, 0, 0, 0, 0]);
    rig.put(IOTCB + 4 * 128, &[0x00]);
    rig.put(DATA, &[0xaa; 512]);
    rig.set(LINEAR_IOSQ_DB, 4);
    assert_eq!(
        rig.complete(1, 64),
        Some((4, 0)),
        "the first submission ran"
    );
    assert_eq!(rig.complete(1, 64), Some((4, 0)), "the second ran");
    assert_eq!(rig.get(DATA, 512), rig.disk.0.lock().unwrap()[..512]);
    // A tag above NUM_TCBS runs (card #2782, stop S8): the driver of
    // macOS writes 63 there and submits tags above it.
    rig.set(NVMMU_NUM_TCBS, 3);
    rig.submit(1, 5, 0x00, 1, (DATA, DATA), [0; 6]);
    assert_eq!(rig.complete(1, 64), Some((5, 0)));
    assert_eq!(rig.reg(NVMMU_NUM_TCBS), 3, "kept and read back");
    rig.set(NVMMU_NUM_TCBS, 63);
    // A queue whose TCB array is at 0 has no TCB: Internal Error.
    rig.set64(NVMMU_IOSQ_TCB_BASE, 0);
    rig.submit(1, 8, 0x00, 1, (DATA, DATA), [0; 6]);
    assert_eq!(rig.complete(1, 64), Some((8, 0x06)));
    rig.set64(NVMMU_IOSQ_TCB_BASE, IOTCB);
    // The chicken bit set again: a PRP of zero is refused.
    let ctrl = rig.reg(UNKNOWN_CTRL);
    rig.set(UNKNOWN_CTRL, ctrl | PRP_NULL_CHECK);
    rig.submit(1, 6, 0x00, 1, (0, 0), [0; 6]);
    assert_eq!(rig.complete(1, 64), Some((6, 0x4002)), "Invalid Field, DNR");
    // Linear queues off: the doorbell does nothing.
    rig.set(LINEAR_SQ_CTRL, 0);
    rig.submit(1, 7, 0x00, 1, (DATA, DATA), [0; 6]);
    assert_eq!(rig.complete(1, 64), None);
}

#[test]
fn a_tag_waits_while_its_completion_queue_is_full() {
    let mut rig = Rig::new();
    rig.boot_as_linux();
    rig.enable_as_linux();
    // An I/O completion queue of two entries holds one completion.
    rig.io_queues(2);
    rig.submit(1, 0, 0x00, 1, (DATA, DATA), [0; 6]);
    rig.submit(1, 1, 0x00, 1, (DATA, DATA), [0; 6]);
    // The waiting tag rides the snapshot: the rest runs on a new ANS2.
    let saved = rig.ans.save_state().unwrap();
    let mut ans = Rig::ans(&rig.memory, &rig.line, &rig.disk, &rig.sart);
    ans.restore_state(&saved).unwrap();
    rig.ans = ans;
    assert_eq!(rig.complete(1, 2), Some((0, 0)));
    assert_eq!(
        rig.complete(1, 2),
        Some((1, 0)),
        "released by the head doorbell"
    );
    assert_eq!(rig.complete(1, 2), None);
}

#[test]
fn a_snapshot_in_the_middle_of_the_io_restores_on_a_new_ans_and_a_reset_powers_it_off() {
    let mut rig = Rig::new();
    rig.boot_as_linux();
    rig.enable_as_linux();
    rig.io_queues(64);
    let saved = rig.ans.save_state().unwrap();
    // A new ANS2 on the same memory and disk, from the section.
    let mut ans = Rig::ans(&rig.memory, &rig.line, &rig.disk, &rig.sart);
    ans.restore_state(&saved).unwrap();
    rig.ans = ans;
    assert_eq!(rig.reg(BOOT_STATUS), BOOT_STATUS_OK);
    assert_eq!(rig.reg(LINEAR_SQ_CTRL), LINEAR_SQ_EN);
    rig.put(DATA, &[0x5a; 512]);
    rig.submit(1, 9, 0x01, 1, (DATA, 0), [100, 0, 0, 0, 0, 0]);
    assert_eq!(rig.complete(1, 64), Some((9, 0)));
    assert_eq!(rig.disk.0.lock().unwrap()[100 * 4096], 0x5a);
    assert!(rig.ans.restore_state(b"{}").is_err());
    // A stop of the CPU disables the controller; a reset powers all off.
    rig.asc_write(CPU_CTRL, 0);
    assert_eq!(rig.reg(0x1c) & 1, 0, "disabled with its coprocessor");
    rig.ans.reset().unwrap();
    assert_eq!(rig.reg(BOOT_STATUS), 0);
    assert_eq!(rig.reg(UNKNOWN_CTRL), 0, "the chicken bit clear (card Z16)");
    assert_eq!(rig.reg(NVMMU_ASQ_TCB_BASE), 0);
}

/// Card #3260, stop G1510: MQES is the number that the tree says, and what
/// it was where the tree says none. 64 is the size of Linux's `apple.c`.
#[test]
fn the_controller_offers_the_queue_entries_it_was_given() {
    let mut rig = Rig::new();
    assert_eq!(rig.reg(0) & 0xffff, 2047, "MQES without a number");
    rig.ans = rig.ans.with_queue_entries(None);
    assert_eq!(rig.reg(0) & 0xffff, 2047);
    let high = rig.reg(4);
    rig.ans = rig.ans.with_queue_entries(Some(64));
    assert_eq!(rig.reg(0) & 0xffff, 64, "the number itself");
    assert_eq!(rig.reg(0) >> 16, 0x0f01, "the rest of CAP");
    assert_eq!(rig.reg(4), high);
    rig.boot_as_linux();
    rig.enable_as_linux();
    // A completion queue of 66 entries: invalid queue size, 1/02h.
    let queue = |entries: u32| [1 | (entries - 1) << 16, 3, 0, 0, 0, 0];
    rig.submit(0, 0, 0x05, 0, (IOCQ, 0), queue(66));
    assert_eq!(
        rig.complete(0, 2).map(|(_, status)| status & 0x7ff),
        Some(0x102)
    );
    rig.io_queues(65);
}

/// Card #3260, stop G1511: the driver of 27.3.1 turns the linear queues on
/// at 0x13c8 and never writes 0x24908 (a trace of our model). A snapshot
/// keeps that.
#[test]
fn the_second_switch_turns_the_linear_queues_on() {
    let mut rig = Rig::new();
    rig.boot_as_linux();
    rig.enable_as_linux();
    rig.set(LINEAR_SQ_CTRL, 0);
    let identify = |rig: &mut Rig| {
        rig.submit(0, 0, 0x06, 0, (DATA, 0), [1, 0, 0, 0, 0, 0]);
        rig.complete(0, 2)
    };
    assert_eq!(identify(&mut rig), None, "both switches are off");
    rig.set(COAST_GUARD, COAST_GUARD_EN);
    assert_eq!(rig.reg(COAST_GUARD), COAST_GUARD_EN);
    assert_eq!(rig.reg(LINEAR_SQ_CTRL), 0);
    assert_eq!(identify(&mut rig), Some((0, 0)));
    let saved = rig.ans.save_state().unwrap();
    rig.ans.restore_state(&saved).unwrap();
    assert_eq!(identify(&mut rig), Some((0, 0)), "after a restore");
    rig.set(COAST_GUARD, 0);
    assert_eq!(identify(&mut rig), None, "off again");
}
