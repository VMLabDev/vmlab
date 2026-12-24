//! The NVMe model against QEMU's `nvme` on `virt` (the register oracle of
//! card Z10), and the behaviour the oracle does not reach.

use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicBool, Ordering};

use vm_memory::{Bytes, GuestAddress};

use super::*;
use crate::qtest_oracle::Comparison;

const ORACLE: &str = include_str!("../../../../docs/hwref/virt-nvme-oracle.json");
const RAM: u64 = 0x4000_0000;
const RAM_BYTES: usize = 64 << 20;
const DISK_BYTES: usize = 4 << 20;
const SERIAL: &str = "vmlab-nvme-0";

/// Where the model differs from QEMU on purpose, as byte ranges of the
/// identify data, each with its reason. Everything else is compared.
const CONTROLLER_DIFFERENCES: &[(usize, usize, &str)] = &[
    (64, 72, "FR: QEMU reports its own version, the model `1.0`"),
    (
        256,
        258,
        "OACS: no format, namespace management, directives or doorbell buffer",
    ),
    (520, 522, "ONCS: dataset management and write zeroes only"),
    (534, 536, "OCFS: no copy command"),
    (536, 540, "SGLS: PRPs only, no SGL"),
];
const NAMESPACE_DIFFERENCES: &[(usize, usize, &str)] = &[
    (
        24,
        25,
        "NSFEAT: no deallocated or unwritten logical block error",
    ),
    (
        33,
        34,
        "DLFEAT: a deallocation is a hint to the image, so a deallocated block reads unknown data",
    ),
];

fn block_byte(offset: usize) -> u8 {
    let (lba, index) = (offset / 512, offset % 512);
    if index < 4 {
        (lba >> (8 * index)) as u8
    } else {
        ((index * 7 + lba * 13) & 0xff) as u8
    }
}

struct MemoryDisk {
    data: Arc<StdMutex<Vec<u8>>>,
    read_only: bool,
    flushes: Arc<StdMutex<usize>>,
    /// The next sync fails.
    fails_once: Arc<AtomicBool>,
}

impl DiskImage for MemoryDisk {
    fn size(&self) -> u64 {
        self.data.lock().unwrap().len() as u64
    }
    fn read_only(&self) -> bool {
        self.read_only
    }
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> vmlab_disk::Result<()> {
        let data = self.data.lock().unwrap();
        let bytes = data
            .get(offset as usize..offset as usize + buf.len())
            .ok_or_else(|| vmlab_disk::Error::Unsupported("test disk range".into()))?;
        buf.copy_from_slice(bytes);
        Ok(())
    }
    fn write_at(&mut self, offset: u64, buf: &[u8]) -> vmlab_disk::Result<()> {
        if self.read_only {
            return Err(vmlab_disk::Error::ReadOnly);
        }
        self.data.lock().unwrap()[offset as usize..offset as usize + buf.len()]
            .copy_from_slice(buf);
        Ok(())
    }
    fn flush(&mut self) -> vmlab_disk::Result<()> {
        *self.flushes.lock().unwrap() += 1;
        if self.fails_once.swap(false, Ordering::SeqCst) {
            return Err(std::io::Error::other("test disk sync").into());
        }
        Ok(())
    }
    fn discard(&mut self, _: u64, _: u64) -> vmlab_disk::Result<()> {
        Ok(())
    }
    fn snapshots(&self) -> vmlab_disk::Result<Vec<vmlab_disk::SnapshotInfo>> {
        Ok(Vec::new())
    }
    fn snapshot_create(&mut self, _: &str, _: u64, _: u64) -> vmlab_disk::Result<()> {
        Err(vmlab_disk::Error::Unsupported("test disk snapshots".into()))
    }
    fn snapshot_apply(&mut self, _: &str) -> vmlab_disk::Result<vmlab_disk::SnapshotInfo> {
        Err(vmlab_disk::Error::Unsupported("test disk snapshots".into()))
    }
    fn snapshot_delete(&mut self, _: &str) -> vmlab_disk::Result<()> {
        Err(vmlab_disk::Error::Unsupported("test disk snapshots".into()))
    }
    fn write_vmstate(&mut self, _: u64, _: &[u8]) -> vmlab_disk::Result<()> {
        Err(vmlab_disk::Error::Unsupported("test disk vmstate".into()))
    }
    fn read_vmstate(&mut self, _: u64, _: &mut [u8]) -> vmlab_disk::Result<()> {
        Err(vmlab_disk::Error::Unsupported("test disk vmstate".into()))
    }
}

#[derive(Default)]
struct Line(AtomicBool);

impl IrqLine for Line {
    fn set_level(&self, high: bool) {
        self.0.store(high, Ordering::SeqCst);
    }
}

/// An MSI-X message pointed at RAM stores its data word there, as in the
/// oracle.
struct ToMemory(GuestMemory, StdMutex<Vec<MsiMessage>>);

impl MsiSink for ToMemory {
    fn signal(&self, message: MsiMessage) {
        self.1.lock().unwrap().push(message);
        let _ = self
            .0
            .write_slice(&message.data.to_le_bytes(), GuestAddress(message.address));
    }
}

struct Rig {
    nvme: Nvme,
    memory: GuestMemory,
    line: Arc<Line>,
    msi: Arc<ToMemory>,
    data: Arc<StdMutex<Vec<u8>>>,
    flushes: Arc<StdMutex<usize>>,
    fails_once: Arc<AtomicBool>,
}

impl Rig {
    fn new(read_only: bool) -> Self {
        let memory = GuestMemory::from_ranges(&[(GuestAddress(RAM), RAM_BYTES)]).unwrap();
        let line = Arc::new(Line::default());
        let msi = Arc::new(ToMemory(memory.clone(), StdMutex::default()));
        let data = Arc::new(StdMutex::new((0..DISK_BYTES).map(block_byte).collect()));
        let flushes = Arc::new(StdMutex::new(0));
        let fails_once = Arc::new(AtomicBool::new(false));
        let disk = Box::new(MemoryDisk {
            data: data.clone(),
            read_only,
            flushes: flushes.clone(),
            fails_once: fails_once.clone(),
        });
        let nvme = Nvme::new(
            "nvme0",
            memory.clone(),
            line.clone(),
            msi.clone(),
            disk,
            SERIAL,
        )
        .unwrap();
        Self {
            nvme,
            memory,
            line,
            msi,
            data,
            flushes,
            fails_once,
        }
    }

    fn cfg_read(&mut self, offset: usize, width: usize) -> u32 {
        let dword = self.nvme.config_read(offset / 4) as u64;
        let pair = dword | (self.nvme.config_read(offset / 4 + 1) as u64) << 32;
        let value = pair >> (8 * (offset % 4));
        (value & ((1u64 << (8 * width)) - 1)) as u32
    }

    fn cfg_write(&mut self, offset: usize, width: usize, value: u32) {
        let bytes = value.to_le_bytes();
        self.nvme
            .config_write(offset / 4, (offset % 4) as u64, &bytes[..width]);
    }

    fn read(&mut self, offset: u64, width: usize) -> u64 {
        let mut data = [0; 8];
        self.nvme.bar_read(0, offset, &mut data[..width]);
        u64::from_le_bytes(data)
    }

    fn write(&mut self, offset: u64, width: usize, value: u64) {
        self.nvme
            .bar_write(0, offset, &value.to_le_bytes()[..width]);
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

    fn intx(&mut self) -> bool {
        self.cfg_read(6, 2) & 0x08 != 0
    }
}

/// The BAR registers, which the PCI root of the machine owns: the sizing
/// and placement that the model's `bars()` produce there.
struct BarRegisters {
    size: u64,
    low: u32,
    high: u32,
}

impl BarRegisters {
    fn read(&self, offset: usize) -> u32 {
        match offset {
            0x10 => (self.low & !((self.size - 1) as u32) & !0xf) | 0x4,
            0x14 => self.high,
            _ => 0,
        }
    }
    fn write(&mut self, offset: usize, value: u32) {
        match offset {
            0x10 => self.low = value,
            0x14 => self.high = value,
            _ => {}
        }
    }
}

fn number(step: &serde_json::Value, key: &str) -> u64 {
    step[key].as_u64().unwrap()
}

fn hex(step: &serde_json::Value) -> Vec<u8> {
    let text = step["hex"].as_str().unwrap();
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

/// Copy QEMU's bytes into `actual` over each named difference.
fn excuse(actual: &mut [u8], expected: &[u8], differences: &[(usize, usize, &str)]) {
    for (start, end, _) in differences {
        actual[*start..*end].copy_from_slice(&expected[*start..*end]);
    }
}

#[test]
fn the_model_matches_qemu_nvme_on_virt_through_qtest() {
    let oracle: serde_json::Value = serde_json::from_str(ORACLE).unwrap();
    assert!(
        oracle.get("error").is_none(),
        "the oracle recorded an error"
    );
    let run = &oracle["runs"][0];
    assert_eq!(run["disk_bytes"].as_u64(), Some(DISK_BYTES as u64));
    let mut rig = Rig::new(false);
    let [bar] = rig.nvme.bars()[..] else {
        panic!("one BAR")
    };
    assert_eq!(bar.index, 0);
    assert_eq!(
        bar.kind,
        BarKind::Mmio64 {
            prefetchable: false
        }
    );
    let mut bars = BarRegisters {
        size: bar.size,
        low: 0,
        high: 0,
    };
    let mut compare = Comparison::new("nvme");
    let mut section = String::new();
    let mut gets = 0;
    let mut unordered: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
    for step in run["steps"].as_array().unwrap() {
        let op = step["op"].as_str().unwrap();
        let mut compare_intx = true;
        match op {
            "note" => {
                section = step["text"].as_str().unwrap().to_owned();
                compare.section(&section);
                gets = 0;
                continue;
            }
            "msix" => continue,
            "cfg_read" => {
                let offset = number(step, "offset") as usize;
                let width = number(step, "width") as usize;
                let actual = if (0x10..0x28).contains(&offset) {
                    bars.read(offset)
                } else {
                    rig.cfg_read(offset, width)
                };
                compare.check(
                    &format!("config {offset:#x}/{width}"),
                    u64::from(actual),
                    number(step, "value"),
                );
            }
            "cfg_write" => {
                let offset = number(step, "offset") as usize;
                let width = number(step, "width") as usize;
                let value = number(step, "value") as u32;
                if (0x10..0x28).contains(&offset) {
                    bars.write(offset, value);
                } else {
                    rig.cfg_write(offset, width, value);
                }
            }
            "bar_read" => {
                let offset = number(step, "offset");
                let width = number(step, "width") as usize;
                let actual = rig.read(offset, width);
                compare.check(
                    &format!("BAR0 {offset:#x}/{width}"),
                    actual,
                    number(step, "value"),
                );
            }
            "bar_write" => {
                let offset = number(step, "offset");
                // A submission doorbell: QEMU runs the commands on its main
                // loop, so whether the completion was there when the script
                // read the status register is a race. The model runs them
                // inside the write.
                compare_intx = !(0x1000..0x2000).contains(&offset) || !offset.is_multiple_of(8);
                rig.write(
                    offset,
                    number(step, "width") as usize,
                    number(step, "value"),
                );
            }
            "put" => {
                rig.put(number(step, "address"), &hex(step));
                continue;
            }
            "get" => {
                let address = number(step, "address");
                let expected = hex(step);
                let mut actual = rig.get(address, expected.len());
                let index = gets;
                gets += 1;
                match (section.as_str(), index, expected.len()) {
                    ("identify the controller", 1, _) => {
                        excuse(&mut actual, &expected, CONTROLLER_DIFFERENCES);
                    }
                    ("identify namespace 1", 1, _) => {
                        excuse(&mut actual, &expected, NAMESPACE_DIFFERENCES);
                    }
                    (s, _, 4096) if s.starts_with("get log page") => {
                        // The effects log lists the commands of each model:
                        // where both list one, the effects agree.
                        for opcode in 0..1024 {
                            let at = 4 * opcode;
                            if actual[at] == 0 {
                                actual[at..at + 4].copy_from_slice(&expected[at..at + 4]);
                            }
                        }
                    }
                    (s, 11, _) if s.starts_with("identify: the structures") => {
                        // CNS 1Ch: QEMU lists the zoned command set too.
                        actual[0] = expected[0];
                    }
                    (s, 14, _) if s.starts_with("identify: the structures") => {
                        // CNS 1Fh is not one the model knows: Invalid Field,
                        // where QEMU answers Invalid Namespace for NSID 0.
                        assert_eq!(&actual[14..16], &[0x05, 0x80]);
                        actual[14..16].copy_from_slice(&expected[14..16]);
                    }
                    ("two commands in one doorbell write", 0 | 1, 16) => {
                        // QEMU completes the two in the order their reads
                        // end, the model in submission order.
                        unordered.push((actual, expected));
                        if unordered.len() == 2 {
                            let mut a: Vec<_> = unordered.iter().map(|p| p.0.clone()).collect();
                            let mut e: Vec<_> = unordered.iter().map(|p| p.1.clone()).collect();
                            a.sort();
                            e.sort();
                            compare.check("both completions", a, e);
                            unordered.clear();
                        }
                        compare.check("INTx", rig.intx(), step["intx"].as_bool().unwrap());
                        continue;
                    }
                    _ => {}
                }
                for (row, (a, e)) in actual.chunks(16).zip(expected.chunks(16)).enumerate() {
                    compare.check(&format!("memory {:#x}", address + 16 * row as u64), a, e);
                }
            }
            other => panic!("unknown oracle op {other}"),
        }
        if compare_intx {
            compare.check("INTx", rig.intx(), step["intx"].as_bool().unwrap());
        }
    }
    let compared = compare.finish();
    assert!(compared > 2000, "only {compared} values compared");
    // INTx follows the interrupt status bit and the disable bit.
    assert!(!rig.line.0.load(Ordering::SeqCst));
    assert!(!rig.msi.1.lock().unwrap().is_empty());
}

// ---- below the oracle ----------------------------------------------------

const ASQ: u64 = RAM + 0x10_0000;
const ACQ: u64 = RAM + 0x11_0000;
const SQ1: u64 = RAM + 0x12_0000;
const CQ1: u64 = RAM + 0x13_0000;
const DATA: u64 = RAM + 0x20_0000;

/// A driver of the queues, as the oracle script drives them.
struct Driver {
    rig: Rig,
    tails: [u32; 2],
    heads: [u32; 2],
    phases: [bool; 2],
    sizes: [u32; 2],
    cid: u16,
}

impl Driver {
    fn new(read_only: bool, cq_entries: u32) -> Self {
        Self::start(Rig::new(read_only), cq_entries)
    }

    /// Bring up a controller that is as after power-on.
    fn start(mut rig: Rig, cq_entries: u32) -> Self {
        rig.put(ACQ, &[0; 16 * 16]);
        rig.put(CQ1, &vec![0; cq_entries as usize * 16]);
        rig.cfg_write(4, 2, 6);
        rig.write(0x24, 4, 15 << 16 | 15);
        rig.write(0x28, 8, ASQ);
        rig.write(0x30, 8, ACQ);
        rig.write(0x14, 4, 0x0046_0001);
        assert_eq!(rig.read(0x1c, 4), 1);
        let mut driver = Self {
            rig,
            tails: [0; 2],
            heads: [0; 2],
            phases: [true; 2],
            sizes: [16, cq_entries],
            cid: 0,
        };
        assert_eq!(
            driver
                .command(0, 0x05, 0, [1 | (cq_entries - 1) << 16, 3, 0, 0], CQ1, 0)
                .1,
            0
        );
        assert_eq!(
            driver
                .command(0, 0x01, 0, [1 | 15 << 16, 1 << 16 | 1, 0, 0], SQ1, 0)
                .1,
            0
        );
        driver
    }

    fn submit(&mut self, qid: usize, opcode: u8, nsid: u32, cdw: [u32; 4], prp1: u64, prp2: u64) {
        self.cid += 1;
        let mut entry = [0u8; 64];
        entry[0] = opcode;
        entry[2..4].copy_from_slice(&self.cid.to_le_bytes());
        entry[4..8].copy_from_slice(&nsid.to_le_bytes());
        entry[24..32].copy_from_slice(&prp1.to_le_bytes());
        entry[32..40].copy_from_slice(&prp2.to_le_bytes());
        for (i, value) in cdw.iter().enumerate() {
            entry[40 + 4 * i..44 + 4 * i].copy_from_slice(&value.to_le_bytes());
        }
        let base = if qid == 0 { ASQ } else { SQ1 };
        self.rig.put(base + u64::from(self.tails[qid]) * 64, &entry);
        self.tails[qid] = (self.tails[qid] + 1) % 16;
    }

    fn ring(&mut self, qid: usize) {
        self.rig
            .write(0x1000 + 8 * qid as u64, 4, u64::from(self.tails[qid]));
    }

    /// The next completion of `qid`, if it has its phase: DW0 and status.
    fn take(&mut self, qid: usize) -> Option<(u32, u16)> {
        let base = if qid == 0 { ACQ } else { CQ1 };
        let entry = self.rig.get(base + u64::from(self.heads[qid]) * 16, 16);
        let word = le16(&entry[14..]);
        if (word & 1 != 0) != self.phases[qid] {
            return None;
        }
        self.heads[qid] = (self.heads[qid] + 1) % self.sizes[qid];
        if self.heads[qid] == 0 {
            self.phases[qid] = !self.phases[qid];
        }
        Some((le32(&entry), word >> 1))
    }

    fn acknowledge(&mut self, qid: usize) {
        self.rig
            .write(0x1004 + 8 * qid as u64, 4, u64::from(self.heads[qid]));
    }

    fn command(
        &mut self,
        qid: usize,
        opcode: u8,
        nsid: u32,
        cdw: [u32; 4],
        prp1: u64,
        prp2: u64,
    ) -> (u32, u16) {
        self.submit(qid, opcode, nsid, cdw, prp1, prp2);
        self.ring(qid);
        let done = self.take(qid).expect("a completion");
        self.acknowledge(qid);
        done
    }
}

#[test]
fn a_full_completion_queue_holds_commands_until_the_host_consumes_entries() {
    let mut d = Driver::new(false, 2);
    // A two-entry completion queue holds one entry: the second flush waits.
    d.submit(1, 0x00, 1, [0; 4], 0, 0);
    d.submit(1, 0x00, 1, [0; 4], 0, 0);
    d.ring(1);
    assert!(d.take(1).is_some());
    assert!(d.take(1).is_none());
    assert!(d.rig.intx());
    d.acknowledge(1);
    assert_eq!(d.take(1), Some((0, 0)));
    d.acknowledge(1);
    assert!(!d.rig.intx());
    assert_eq!(*d.rig.flushes.lock().unwrap(), 2);
}

#[test]
fn a_read_only_namespace_refuses_writes_and_says_so_in_identify() {
    let mut d = Driver::new(true, 16);
    let mut data = vec![0; 4096];
    d.rig.put(DATA, &data);
    assert_eq!(d.command(0, 0x06, 1, [0; 4], DATA, 0), (0, 0));
    assert_eq!(d.rig.get(DATA + 99, 1), [1]);
    assert_eq!(
        d.command(1, 0x01, 1, [0, 0, 0, 0], DATA, 0).1,
        status::WRITE_PROTECTED
    );
    assert_eq!(
        d.command(1, 0x08, 1, [0, 0, 0, 0], 0, 0).1,
        status::WRITE_PROTECTED
    );
    assert_eq!(d.command(1, 0x02, 1, [3, 0, 0, 0], DATA, 0), (0, 0));
    data.truncate(512);
    data.copy_from_slice(&d.rig.get(DATA, 512));
    assert_eq!(data, (3 * 512..4 * 512).map(block_byte).collect::<Vec<_>>());
}

#[test]
fn a_snapshot_restores_the_queues_mid_stream_and_reset_forgets_them() {
    let mut d = Driver::new(false, 16);
    d.rig.put(DATA, &[0x5a; 512]);
    assert_eq!(d.command(1, 0x01, 1, [40, 0, 0, 0], DATA, 0), (0, 0));
    // One completion the host has not consumed when the state is saved.
    d.submit(1, 0x00, 1, [0; 4], 0, 0);
    d.ring(1);
    let saved = d.rig.nvme.save_state().unwrap();
    // A controller on the same RAM and image, as after a restore.
    let disk = Box::new(MemoryDisk {
        data: d.rig.data.clone(),
        read_only: false,
        flushes: d.rig.flushes.clone(),
        fails_once: d.rig.fails_once.clone(),
    });
    let mut restored = Nvme::new(
        "nvme0",
        d.rig.memory.clone(),
        d.rig.line.clone(),
        d.rig.msi.clone(),
        disk,
        SERIAL,
    )
    .unwrap();
    assert!(restored.restore_state(&saved[..saved.len() - 1]).is_err());
    restored.restore_state(&saved).unwrap();
    assert_eq!(restored.save_state().unwrap(), saved);
    d.rig.nvme = restored;
    assert!(d.rig.intx());
    assert_eq!(d.rig.read(0x1c, 4), 1);
    assert_eq!(d.take(1), Some((0, 0)));
    d.acknowledge(1);
    assert!(!d.rig.intx());
    // The restored controller goes on from the same queue positions.
    assert_eq!(
        d.command(1, 0x02, 1, [40, 0, 0, 0], DATA + 0x1000, 0),
        (0, 0)
    );
    assert_eq!(d.rig.get(DATA + 0x1000, 512), vec![0x5a; 512]);
    d.rig.nvme.reset().unwrap();
    assert_eq!(d.rig.read(0x1c, 4), 0);
    assert_eq!(d.rig.read(0x24, 4), 0);
    assert_eq!(d.rig.cfg_read(4, 2), 0);
    assert!(!d.rig.intx());
}

#[test]
fn the_serial_number_must_fit_identify() {
    let memory = GuestMemory::from_ranges(&[(GuestAddress(RAM), 0x1000)]).unwrap();
    let line: Arc<dyn IrqLine> = Arc::new(Line::default());
    let msi: Arc<dyn MsiSink> = Arc::new(ToMemory(memory.clone(), StdMutex::default()));
    let disk = || -> Box<dyn DiskImage> {
        Box::new(MemoryDisk {
            data: Arc::new(StdMutex::new(vec![0; 4096])),
            read_only: false,
            flushes: Arc::default(),
            fails_once: Arc::default(),
        })
    };
    for serial in ["", "123456789012345678901", "tab\there"] {
        assert!(
            Nvme::new(
                "n",
                memory.clone(),
                line.clone(),
                msi.clone(),
                disk(),
                serial
            )
            .is_err()
        );
    }
    assert!(Nvme::new("n", memory, line, msi, disk(), "12345678901234567890").is_ok());
}

#[test]
fn a_prp_list_that_links_to_itself_is_refused() {
    let mut d = Driver::new(false, 16);
    // PRP2 is the last entry of a list page and holds its own address: a
    // link that is not the start of a page.
    let link = RAM + 0x40_0000 - 8;
    d.rig.put(link, &link.to_le_bytes());
    assert_eq!(
        d.command(1, 0x02, 1, [0, 0, 23, 0], DATA, link).1,
        status::INVALID_PRP_OFFSET
    );
    // A link to the start of its own page goes forward through the entries
    // of that page, so the transfer ends: here at a misaligned entry.
    let page = RAM + 0x50_0000;
    d.rig.put(page + 4096 - 8, &page.to_le_bytes());
    d.rig.put(page, &(DATA + 0x1000).to_le_bytes());
    d.rig.put(page + 8, &(DATA + 0x2001).to_le_bytes());
    assert_eq!(
        d.command(1, 0x02, 1, [0, 0, 23, 0], DATA, page + 4096 - 8)
            .1,
        status::INVALID_PRP_OFFSET
    );
    // The controller still answers.
    assert_eq!(d.command(1, 0x00, 1, [0; 4], 0, 0), (0, 0));
}

/// Force Unit Access and the volatile write cache on the queues of the PCI
/// function: a write or a write of zeroes with FUA syncs the image before it
/// completes, a plain one does not, and with the cache off each one does. The
/// controller says in identify that it has the cache (VWC bit 0). Before the
/// fix none of them synced.
#[test]
fn writes_with_fua_and_writes_without_the_cache_sync_the_image() {
    let mut d = Driver::new(false, 16);
    assert_eq!(d.command(0, 0x06, 0, [1, 0, 0, 0], DATA, 0), (0, 0));
    assert_eq!(d.rig.get(DATA + 525, 1)[0] & 1, 1);
    let flushes = d.rig.flushes.clone();
    let syncs = || *flushes.lock().unwrap();
    const FUA: u32 = 1 << 30;
    for (opcode, dword12, count) in [(0x01, 0, 0), (0x01, FUA, 1), (0x08, 0, 1), (0x08, FUA, 2)] {
        assert_eq!(d.command(1, opcode, 1, [0, 0, dword12, 0], DATA, 0), (0, 0));
        assert_eq!(syncs(), count);
    }
    // The cache off: what it holds is synced, then every write.
    assert_eq!(d.command(0, 0x09, 0, [6, 0, 0, 0], 0, 0), (0, 0));
    assert_eq!(syncs(), 3);
    assert_eq!(d.command(1, 0x01, 1, [0; 4], DATA, 0), (0, 0));
    assert_eq!(d.command(1, 0x08, 1, [0; 4], DATA, 0), (0, 0));
    assert_eq!(syncs(), 5);
    assert_eq!(d.command(1, 0x02, 1, [0; 4], DATA, 0), (0, 0));
    assert_eq!(d.command(0, 0x09, 0, [6, 1, 0, 0], 0, 0), (0, 0));
    assert_eq!(d.command(1, 0x01, 1, [0; 4], DATA, 0), (0, 0));
    assert_eq!(syncs(), 5);
}

/// A machine reset keeps a failed sync that no flush reported: the log names
/// it, and the first flush after the reset fails. The one after it works, and
/// the next reset logs nothing. Before the fix the reset forgot the failure.
///
/// The logger is one for the process, so the test runs itself in a child.
#[test]
fn a_machine_reset_keeps_and_logs_a_failed_sync_that_no_flush_reported() {
    struct Stderr;
    impl log::Log for Stderr {
        fn enabled(&self, _: &log::Metadata<'_>) -> bool {
            true
        }
        fn log(&self, record: &log::Record<'_>) {
            eprintln!("{} {}", record.level(), record.args());
        }
        fn flush(&self) {}
    }

    const CHILD: &str = "VMLAB_HV_NVME_RESET_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let name = concat!(
            module_path!(),
            "::a_machine_reset_keeps_and_logs_a_failed_sync_that_no_flush_reported"
        );
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name.split_once("::").unwrap().1, "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{text}");
        let lines: Vec<_> = text
            .lines()
            .filter(|line| line.contains("the machine resets after a failed sync"))
            .collect();
        assert_eq!(lines.len(), 1, "{text}");
        assert!(lines[0].starts_with("WARN nvme0: "), "{text}");
        let late = text.matches("WARN nvme0: abandoned disk sync failed");
        assert_eq!(late.count(), 1, "{text}");
        return;
    }
    log::set_logger(&Stderr).unwrap();
    log::set_max_level(log::LevelFilter::Warn);

    const FUA: u32 = 1 << 30;
    const FAILED: (u32, u16) = (0, 0x06);
    let mut d = Driver::new(false, 16);
    // The sync of the second write covers the first one, whose loss only a
    // flush can report.
    assert_eq!(d.command(1, 0x01, 1, [0; 4], DATA, 0), (0, 0));
    d.rig.fails_once.store(true, Ordering::SeqCst);
    assert_eq!(d.command(1, 0x01, 1, [1, 0, FUA, 0], DATA, 0), FAILED);
    crate::Resettable::reset(&mut d.rig.nvme).unwrap();

    let mut d = Driver::start(d.rig, 16);
    assert_eq!(d.command(1, 0x00, 1, [0; 4], 0, 0), FAILED);
    assert_eq!(d.command(1, 0x00, 1, [0; 4], 0, 0), (0, 0));
    crate::Resettable::reset(&mut d.rig.nvme).unwrap();

    // Hold the sync result until reset has discarded the waiting command.
    let mut d = Driver::start(d.rig, 16);
    let nvme = &mut d.rig.nvme;
    let result = Arc::default();
    nvme.sync_errors.started(false);
    nvme.flushing = Some(Flushing {
        waiters: vec![nvme.waiter(1, 1, true)],
        result: Arc::clone(&result),
        thread: None,
    });
    crate::Resettable::reset(nvme).unwrap();
    *result.lock() = Some(Err(std::io::Error::other("late sync failure")));
    assert_eq!(nvme.advance_flush(false), Advance::Done);
    let mut d = Driver::start(d.rig, 16);
    assert_eq!(d.command(1, 0x00, 1, [0; 4], 0, 0), FAILED);
    assert_eq!(d.command(1, 0x00, 1, [0; 4], 0, 0), (0, 0));
}

/// Card Z16: a namespace of 4096-byte blocks, as the ANS2's. Identify
/// namespace counts the image in them and selects LBA format 4 (LBADS 12),
/// and a read of one block at LBA 3 reads bytes 12288 to 16383. An image
/// under one block is refused.
#[test]
fn a_namespace_of_4k_blocks_counts_and_reads_in_them() {
    let mut d = Driver::new(false, 16);
    let small = Box::new(MemoryDisk {
        data: Arc::new(StdMutex::new(vec![0; 512])),
        read_only: false,
        flushes: Arc::default(),
        fails_once: Arc::default(),
    });
    let small = Nvme::new(
        "small",
        d.rig.memory.clone(),
        d.rig.line.clone(),
        d.rig.msi.clone(),
        small,
        SERIAL,
    )
    .unwrap();
    assert!(small.with_4k_blocks().is_err(), "an image under one block");
    // The format is a property of the namespace from its construction; the
    // driver's queues stay as they are.
    d.rig.nvme.lba_format = 4;
    d.rig.put(DATA, &[0; 4096]);
    assert_eq!(d.command(0, 0x06, 1, [0; 4], DATA, 0), (0, 0));
    let nsze = u64::from_le_bytes(d.rig.get(DATA, 8).try_into().unwrap());
    assert_eq!(nsze, DISK_BYTES as u64 / 4096);
    assert_eq!(d.rig.get(DATA + 26, 1), [4], "FLBAS");
    assert_eq!(
        d.rig.get(DATA + 0x80 + 4 * 4 + 2, 1),
        [12],
        "LBADS of format 4"
    );
    assert_eq!(d.command(1, 0x02, 1, [3, 0, 0, 0], DATA, 0), (0, 0));
    assert_eq!(
        d.rig.get(DATA, 4096),
        (3 * 4096..4 * 4096).map(block_byte).collect::<Vec<_>>()
    );
}
