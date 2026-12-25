//! P3 of the DART (card Z9): the registers, the tables and the faults
//! against Linux's `apple-dart.c` and `io-pgtable-dart.c` (W4), through the
//! window that a device behind the DART reads and writes.

use std::os::fd::FromRawFd;

use vm_memory::{Bytes, FileOffset, GuestAddress, GuestMemoryBackend as _};

use super::*;
use crate::virtio::testing::RecIrq;

/// Guest RAM of the test: 4 MiB at the base of the M1's RAM, from a memfd.
const RAM: u64 = 0x8_0000_0000;
const RAM_SIZE: usize = 4 << 20;
/// The first-level and the second-level table.
const L1: u64 = RAM;
const L2: u64 = RAM + PAGE;
/// Pages of data.
const DATA: u64 = RAM + 8 * PAGE;
/// A bus address in the 32 bits that Linux uses, as its allocator gives
/// them: near the top.
const IOVA: u64 = 0xffff_0000;

fn ram() -> GuestMemory {
    // SAFETY: memfd_create with a NUL-terminated name; the fd is owned by
    // the File below.
    let fd = unsafe { libc::memfd_create(c"dart-test".as_ptr(), libc::MFD_CLOEXEC) };
    assert!(fd >= 0, "memfd_create: {}", std::io::Error::last_os_error());
    // SAFETY: a fresh fd that nothing else owns.
    let file = unsafe { std::fs::File::from_raw_fd(fd) };
    file.set_len(RAM_SIZE as u64).unwrap();
    GuestMemory::from_ranges_with_files([(
        GuestAddress(RAM),
        RAM_SIZE,
        Some(FileOffset::new(file, 0)),
    )])
    .unwrap()
}

struct Rig {
    ram: GuestMemory,
    dart: Dart,
    window: GuestMemory,
    irq: Arc<RecIrq>,
}

impl Rig {
    fn new(bypass: bool) -> Self {
        let ram = ram();
        let mut dart = Dart::new("apple/dart-test", ram.clone(), bypass);
        let irq = Arc::new(RecIrq::default());
        dart.set_irq(irq.clone());
        let window = dart.window(0).unwrap();
        Self {
            ram,
            dart,
            window,
            irq,
        }
    }

    fn read(&mut self, offset: u64) -> u32 {
        let mut bytes = [0u8; 4];
        self.dart.read(offset, &mut bytes);
        u32::from_le_bytes(bytes)
    }

    fn write(&mut self, offset: u64, value: u32) {
        self.dart.write(offset, &value.to_le_bytes());
    }

    /// What Linux's `apple_dart_hw_reset` does at probe.
    fn linux_reset(&mut self) {
        assert_eq!(self.read(reg::CONFIG) & CONFIG_LOCK, 0);
        for sid in 0..STREAMS as u64 {
            self.write(reg::TCR + 4 * sid, 0);
            for n in 0..TTBRS as u64 {
                self.write(reg::TTBR + 16 * sid + 4 * n, 0);
            }
        }
        self.write(reg::STREAMS_ENABLE, u32::MAX);
        let error = self.read(reg::ERROR);
        self.write(reg::ERROR, error);
        self.invalidate(0xffff);
    }

    /// The stream command of `apple_dart_t8020_hw_stream_command`.
    fn invalidate(&mut self, streams: u32) {
        self.write(reg::STREAM_SELECT, streams);
        self.write(reg::STREAM_COMMAND, COMMAND_INVALIDATE);
        assert_eq!(self.read(reg::STREAM_COMMAND) & COMMAND_BUSY, 0);
    }

    /// Stream `sid` translating through the tables at L1, as
    /// `apple_dart_setup_translation` sets it.
    fn translate(&mut self, sid: u64) {
        self.write(reg::TTBR + 16 * sid, TTBR_VALID | (L1 >> 12) as u32);
        for n in 1..TTBRS as u64 {
            self.write(reg::TTBR + 16 * sid + 4 * n, 0);
        }
        self.write(reg::TCR + 4 * sid, TCR_TRANSLATE);
        self.invalidate(1 << sid);
    }

    /// Map bus page `iova` to `address` with the bits `flags`, as
    /// `dart_map_pages` writes the entries.
    fn map(&self, iova: u64, address: u64, flags: u64) {
        let l1_index = (iova >> 25) & 0x7ff;
        self.ram
            .write_obj((L2 | PTE_VALID).to_le(), GuestAddress(L1 + 8 * l1_index))
            .unwrap();
        let l2_index = (iova >> 14) & 0x7ff;
        let pte = address | flags | PTE_VALID | (1 << 1) | (0xfff << 40);
        self.ram
            .write_obj(pte.to_le(), GuestAddress(L2 + 8 * l2_index))
            .unwrap();
    }

    fn unmap(&self, iova: u64) {
        let l2_index = (iova >> 14) & 0x7ff;
        self.ram
            .write_obj(0u64, GuestAddress(L2 + 8 * l2_index))
            .unwrap();
    }

    fn window_read(&self, iova: u64) -> u32 {
        self.window.read_obj(GuestAddress(iova)).unwrap()
    }

    fn window_write(&self, iova: u64, value: u32) {
        self.window.write_obj(value, GuestAddress(iova)).unwrap();
    }

    fn ram_read(&self, address: u64) -> u32 {
        self.ram.read_obj(GuestAddress(address)).unwrap()
    }

    fn level(&self) -> bool {
        *self.irq.level.lock()
    }
}

#[test]
fn the_parameters_name_a_16k_page_and_whether_bypass_is_supported() {
    let mut rig = Rig::new(false);
    assert_eq!((rig.read(reg::PARAMS1) >> 24) & 0xf, 14);
    assert_eq!(rig.read(reg::PARAMS2) & PARAMS2_BYPASS, 0);
    let mut rig = Rig::new(true);
    assert_eq!(rig.read(reg::PARAMS2) & PARAMS2_BYPASS, PARAMS2_BYPASS);
    // The registers of the 16 streams, and nothing past them.
    rig.write(reg::TCR + 4 * 15, TCR_TRANSLATE);
    assert_eq!(rig.read(reg::TCR + 4 * 15), TCR_TRANSLATE);
    rig.write(reg::TTBR + 16 * 15 + 12, TTBR_VALID | 0x1234);
    assert_eq!(rig.read(reg::TTBR + 16 * 15 + 12), TTBR_VALID | 0x1234);
    rig.write(reg::TTBR + 16 * 16, TTBR_VALID);
    assert_eq!(rig.read(reg::TTBR + 16 * 16), 0);
    rig.write(reg::STREAMS_ENABLE, u32::MAX);
    assert_eq!(rig.read(reg::STREAMS_ENABLE), 0xffff);
}

#[test]
fn a_device_reaches_nothing_until_its_stream_translates() {
    let mut rig = Rig::new(false);
    rig.ram
        .write_obj(0xa5a5_a5a5u32, GuestAddress(DATA))
        .unwrap();
    rig.map(IOVA, DATA, 0);
    // Tables but no TCR: nothing.
    rig.linux_reset();
    assert_eq!(rig.window_read(IOVA), 0);
    assert_eq!(rig.dart.window(0).unwrap().iter().count(), 1);
    rig.translate(0);
    assert_eq!(rig.window_read(IOVA), 0xa5a5_a5a5);
    assert_eq!(rig.window_read(IOVA + 0x100), 0);
    assert!(!rig.level());
}

#[test]
fn reads_and_writes_through_the_window_are_the_ram_of_the_page() {
    let mut rig = Rig::new(false);
    rig.linux_reset();
    rig.map(IOVA, DATA, 0);
    rig.map(IOVA + PAGE, DATA + 3 * PAGE, 0);
    rig.translate(0);
    rig.window_write(IOVA + 8, 0x1122_3344);
    assert_eq!(rig.ram_read(DATA + 8), 0x1122_3344);
    rig.ram
        .write_obj(0x5566_7788u32, GuestAddress(DATA + 3 * PAGE + 4))
        .unwrap();
    assert_eq!(rig.window_read(IOVA + PAGE + 4), 0x5566_7788);
    // A copy across the two pages lands in two pages of RAM that do not
    // follow each other.
    rig.window
        .write_slice(&[0xee; 8], GuestAddress(IOVA + PAGE - 4))
        .unwrap();
    assert_eq!(rig.ram_read(DATA + PAGE - 4), 0xeeee_eeee);
    assert_eq!(rig.ram_read(DATA + 3 * PAGE), 0xeeee_eeee);
    assert_eq!(rig.ram_read(DATA + PAGE), 0);
    assert!(!rig.level());
}

#[test]
fn a_change_of_the_tables_takes_effect_at_the_invalidation() {
    let mut rig = Rig::new(false);
    rig.linux_reset();
    rig.ram.write_obj(1u32, GuestAddress(DATA)).unwrap();
    rig.ram.write_obj(2u32, GuestAddress(DATA + PAGE)).unwrap();
    rig.map(IOVA, DATA, 0);
    rig.translate(0);
    assert_eq!(rig.window_read(IOVA), 1);
    rig.unmap(IOVA);
    rig.map(IOVA, DATA + PAGE, 0);
    // The TLB holds the old page.
    assert_eq!(rig.window_read(IOVA), 1);
    // An invalidation of another stream leaves this one.
    rig.invalidate(1 << 1);
    assert_eq!(rig.window_read(IOVA), 1);
    rig.invalidate(1);
    assert_eq!(rig.window_read(IOVA), 2);
    // An unmap and its invalidation take the page away.
    rig.unmap(IOVA);
    rig.invalidate(1);
    assert_eq!(rig.window_read(IOVA), 0);
}

#[test]
fn a_write_to_an_unmapped_address_is_dropped_and_raises_the_error() {
    let mut rig = Rig::new(false);
    rig.linux_reset();
    rig.map(IOVA, DATA, 0);
    rig.translate(0);
    let unmapped = IOVA + PAGE + 0x40;
    rig.window_write(unmapped, 0xdead_beef);
    assert_eq!(rig.window_read(unmapped), 0);
    let error = rig.read(reg::ERROR);
    assert_eq!(error, ERROR_FLAG | Fault::NoPte.code());
    assert_eq!(rig.read(reg::ERROR_ADDR_LO), unmapped as u32);
    assert_eq!(rig.read(reg::ERROR_ADDR_HI), 0);
    assert!(rig.level());
    // The first error holds until it is cleared.
    rig.window_write(0x4000_0000, 1);
    assert_eq!(rig.read(reg::ERROR), error);
    // Linux writes back what it read, as `apple_dart_t8020_irq` does.
    rig.write(reg::ERROR, error);
    assert_eq!(rig.read(reg::ERROR), 0);
    assert!(!rig.level());
    // An address with no first-level entry.
    rig.window_write(0x4000_0000, 1);
    assert_eq!(rig.read(reg::ERROR), ERROR_FLAG | Fault::NoPmd.code());
    assert_eq!(rig.read(reg::ERROR_ADDR_LO), 0x4000_0000);
    // Nothing reached RAM.
    for page in 0..(RAM_SIZE as u64 / PAGE) {
        if RAM + page * PAGE != L1 && RAM + page * PAGE != L2 {
            assert_eq!(rig.ram_read(RAM + page * PAGE + 0x40), 0);
        }
    }
}

#[test]
fn a_page_without_write_is_read_and_a_write_to_it_faults() {
    let mut rig = Rig::new(false);
    rig.linux_reset();
    rig.ram
        .write_obj(0x0102_0304u32, GuestAddress(DATA))
        .unwrap();
    rig.map(IOVA, DATA, PTE_NO_WRITE);
    rig.translate(0);
    assert_eq!(rig.window_read(IOVA), 0x0102_0304);
    rig.window_write(IOVA, 0xffff_ffff);
    assert_eq!(rig.ram_read(DATA), 0x0102_0304);
    // The private copy is gone: the window shows RAM again.
    assert_eq!(rig.window_read(IOVA), 0x0102_0304);
    rig.ram.write_obj(7u32, GuestAddress(DATA)).unwrap();
    assert_eq!(rig.window_read(IOVA), 7);
    assert_eq!(rig.read(reg::ERROR), ERROR_FLAG | Fault::Write.code());
    assert!(rig.level());
    rig.write(reg::ERROR, ERROR_FLAG | Fault::Write.code());
    assert!(!rig.level());
    // A page without read, which Linux maps for a buffer that the device
    // fills, takes the device's writes.
    rig.map(IOVA + PAGE, DATA + PAGE, PTE_NO_READ);
    rig.invalidate(1);
    rig.window_write(IOVA + PAGE + 8, 0x0bad_f00d);
    assert_eq!(rig.ram_read(DATA + PAGE + 8), 0x0bad_f00d);
    assert_eq!(rig.read(reg::ERROR), 0);
    // A page with neither is no page.
    rig.map(IOVA + 2 * PAGE, DATA + 2 * PAGE, PTE_NO_READ | PTE_NO_WRITE);
    rig.invalidate(1);
    rig.window_write(IOVA + 2 * PAGE, 1);
    assert_eq!(rig.ram_read(DATA + 2 * PAGE), 0);
    assert_eq!(rig.read(reg::ERROR), ERROR_FLAG | Fault::NoPte.code());
}

#[test]
fn the_translation_of_the_tables_and_its_faults() {
    let mut rig = Rig::new(false);
    rig.linux_reset();
    assert_eq!(rig.dart.translate(0, IOVA, false), Err(Fault::NoTtbr));
    rig.map(IOVA, DATA, PTE_NO_READ);
    rig.map(IOVA + PAGE, DATA + PAGE, PTE_NO_WRITE);
    rig.translate(0);
    assert_eq!(rig.dart.translate(0, IOVA + 4, true), Ok(DATA + 4));
    assert_eq!(rig.dart.translate(0, IOVA, false), Err(Fault::Read));
    assert_eq!(
        rig.dart.translate(0, IOVA + PAGE + 8, false),
        Ok(DATA + PAGE + 8)
    );
    assert_eq!(rig.dart.translate(0, IOVA + PAGE, true), Err(Fault::Write));
    assert_eq!(
        rig.dart.translate(0, IOVA + 2 * PAGE, false),
        Err(Fault::NoPte)
    );
    assert_eq!(rig.dart.translate(0, 0, false), Err(Fault::NoPmd));
    // TTBR 1 is the bus addresses from 1 << 36, which Linux leaves invalid.
    assert_eq!(rig.dart.translate(0, 1 << 36, false), Err(Fault::NoTtbr));
    // A disabled stream reaches nothing.
    rig.write(reg::STREAMS_ENABLE, 0xfffe);
    assert_eq!(rig.dart.translate(0, IOVA + 4, false), Err(Fault::NoTtbr));
    rig.invalidate(1);
    assert_eq!(rig.window_read(IOVA + PAGE), 0);
}

#[test]
fn bypass_makes_a_bus_address_the_physical_address_when_supported() {
    let mut rig = Rig::new(true);
    rig.linux_reset();
    rig.ram
        .write_obj(0x600d_cafeu32, GuestAddress(DATA))
        .unwrap();
    rig.write(reg::TCR, TCR_BYPASS | TCR_BYPASS_DAPF);
    rig.invalidate(1);
    assert_eq!(rig.dart.translate(0, DATA, true), Ok(DATA));
    assert_eq!(rig.window_read(DATA), 0x600d_cafe);
    rig.window_write(DATA + 4, 9);
    assert_eq!(rig.ram_read(DATA + 4), 9);
    // Back to translation: the tables decide again.
    rig.map(IOVA, DATA, 0);
    rig.translate(0);
    assert_eq!(rig.window_read(DATA), 0);
    assert_eq!(rig.window_read(IOVA), 0x600d_cafe);

    // A DART without bypass ignores the bit.
    let mut rig = Rig::new(false);
    rig.linux_reset();
    rig.ram.write_obj(1u32, GuestAddress(DATA)).unwrap();
    rig.write(reg::TCR, TCR_BYPASS);
    rig.invalidate(1);
    assert_eq!(rig.window_read(DATA), 0);
}

#[test]
fn the_lock_holds_the_tcrs_and_ttbrs_until_a_reset() {
    let mut rig = Rig::new(false);
    rig.linux_reset();
    rig.map(IOVA, DATA, 0);
    rig.ram.write_obj(3u32, GuestAddress(DATA)).unwrap();
    rig.translate(0);
    rig.write(reg::CONFIG, CONFIG_LOCK);
    rig.write(reg::CONFIG, 0);
    assert_eq!(rig.read(reg::CONFIG) & CONFIG_LOCK, CONFIG_LOCK);
    rig.write(reg::TCR, 0);
    rig.write(reg::TTBR, 0);
    assert_eq!(rig.read(reg::TCR), TCR_TRANSLATE);
    rig.invalidate(1);
    assert_eq!(rig.window_read(IOVA), 3);
    // A reset of the machine: the registers and the TLB are empty.
    rig.window_write(0x1000, 1);
    assert!(rig.level());
    rig.dart.reset().unwrap();
    assert_eq!(rig.read(reg::CONFIG), 0);
    assert_eq!(rig.read(reg::TCR), 0);
    assert_eq!(rig.read(reg::ERROR), 0);
    assert!(!rig.level());
    assert_eq!(rig.window_read(IOVA), 0);
    assert_eq!(rig.dart.windows[0].1.tlb(), Tlb::Off);
}

#[test]
fn a_snapshot_brings_back_the_registers_and_the_translation() {
    let mut rig = Rig::new(false);
    rig.linux_reset();
    rig.map(IOVA, DATA, 0);
    rig.ram.write_obj(0x5a5au32, GuestAddress(DATA)).unwrap();
    rig.translate(0);
    rig.window_write(0x1000, 1);
    let error = rig.read(reg::ERROR);
    let saved = rig.dart.save_state().unwrap();
    assert_eq!(rig.dart.state_id(), "apple/dart-test");
    rig.dart.reset().unwrap();
    assert_eq!(rig.window_read(IOVA), 0);
    rig.dart.restore_state(&saved).unwrap();
    assert_eq!(rig.window_read(IOVA), 0x5a5a);
    assert_eq!(rig.read(reg::TCR), TCR_TRANSLATE);
    assert_eq!(rig.read(reg::ERROR), error);
    assert!(rig.level());
}

#[test]
fn a_device_write_through_the_window_is_a_write_to_the_ram_region() {
    let mut rig = Rig::new(false);
    let seen = Arc::new(Mutex::new(Vec::new()));
    {
        let seen = seen.clone();
        let region = rig.ram.iter().next().unwrap();
        assert!(
            region
                .get_mmap()
                .bitmap()
                .watch(Box::new(move |offset, len| {
                    seen.lock().push((offset, len))
                }))
        );
    }
    rig.linux_reset();
    rig.map(IOVA, DATA + 2 * PAGE, 0);
    rig.translate(0);
    seen.lock().clear();
    rig.window
        .write_slice(&[1; 16], GuestAddress(IOVA + 0x20))
        .unwrap();
    assert_eq!(
        seen.lock().as_slice(),
        &[((DATA + 2 * PAGE + 0x20 - RAM) as usize, 16)]
    );
    // A dropped write is no write to RAM.
    seen.lock().clear();
    rig.window_write(IOVA + PAGE, 1);
    assert!(seen.lock().is_empty());
}

#[test]
fn a_window_needs_ram_mapped_from_a_file() {
    let ram = GuestMemory::from_ranges(&[(GuestAddress(RAM), RAM_SIZE)]).unwrap();
    let mut dart = Dart::new("apple/dart-test", ram, false);
    assert!(dart.window(0).is_err());
    let mut dart = Dart::new("apple/dart-test", self::ram(), false);
    assert!(dart.window(STREAMS).is_err());
    // A second call gives the same window.
    let a = dart.window(3).unwrap();
    let b = dart.window(3).unwrap();
    assert_eq!(
        a.iter().next().unwrap().as_ptr(),
        b.iter().next().unwrap().as_ptr()
    );
}

/// The seam of K1 below S1: a virtio-blk device on a virtio-mmio transport
/// behind the DART, given the window of its stream as its memory, serves a
/// read and a write of the driver, whose rings and buffers are at bus
/// addresses that only the tables turn into RAM.
#[test]
fn a_virtio_block_device_behind_the_dart_does_dma_through_it() {
    use crate::virtio::block::Block;
    use crate::virtio::mmio::{F_ACCESS_PLATFORM, VirtioMmio};
    use crate::virtio::testing::MemDisk;
    use vm_memory::Le16;

    let mut rig = Rig::new(false);
    rig.linux_reset();
    // The rings in one page, the request header and status in another, and
    // the data buffer in a third, each at a bus address far from its RAM.
    let (rings, header, data) = (IOVA, IOVA + PAGE, IOVA + 2 * PAGE);
    let (rings_pa, header_pa, data_pa) = (DATA + 5 * PAGE, DATA, DATA + 9 * PAGE);
    rig.map(rings, rings_pa, 0);
    rig.map(header, header_pa, 0);
    rig.map(data, data_pa, 0);
    rig.translate(0);

    let disk = MemDisk::new(64 * 1024);
    let content = disk.content();
    let block = Block::new("virtio-blk@dart", Box::new(disk));
    let irq = Arc::new(RecIrq::default());
    let mut mmio = VirtioMmio::new(
        "virtio-dart",
        Box::new(block),
        rig.window.clone(),
        irq.clone(),
    )
    .with_access_platform();
    let write32 =
        |mmio: &mut VirtioMmio, offset: u64, value: u32| mmio.write(offset, &value.to_le_bytes());
    let read32 = |mmio: &mut VirtioMmio, offset: u64| {
        let mut bytes = [0u8; 4];
        mmio.read(offset, &mut bytes);
        u32::from_le_bytes(bytes)
    };
    write32(&mut mmio, 0x070, 1);
    write32(&mut mmio, 0x070, 3);
    write32(&mut mmio, 0x024, 1);
    write32(&mut mmio, 0x014, 1);
    assert_ne!(
        read32(&mut mmio, 0x010) & (F_ACCESS_PLATFORM >> 32) as u32,
        0
    );
    write32(
        &mut mmio,
        0x020,
        ((1u64 << 32 | F_ACCESS_PLATFORM) >> 32) as u32,
    );
    write32(&mut mmio, 0x070, 0xb);
    assert_eq!(read32(&mut mmio, 0x070), 0xb);
    let (desc, avail, used) = (rings, rings + 0x1000, rings + 0x2000);
    write32(&mut mmio, 0x030, 0);
    write32(&mut mmio, 0x038, 8);
    for (low, address) in [(0x080, desc), (0x090, avail), (0x0a0, used)] {
        write32(&mut mmio, low, address as u32);
        write32(&mut mmio, low + 4, (address >> 32) as u32);
    }
    write32(&mut mmio, 0x044, 1);
    write32(&mut mmio, 0x070, 0xf);
    assert_eq!(read32(&mut mmio, 0x070), 0xf);

    // The driver writes the rings into RAM, where the tables say that the
    // bus addresses are: a read of sector 2, then a write of sector 5.
    let ram = rig.ram.clone();
    let translate = |iova: u64| rig.dart.translate(0, iova, false).unwrap();
    let request = |n: u16, kind: u32, sector: u64| {
        let base = n * 3;
        let head = header + u64::from(n) * 0x100;
        for (i, (address, len, flags)) in [
            (head, 16u32, 1u16),
            (data, 512, if kind == 0 { 3 } else { 1 }),
            (head + 0x80, 1, 2),
        ]
        .into_iter()
        .enumerate()
        {
            let mut d = [0u8; 16];
            d[0..8].copy_from_slice(&address.to_le_bytes());
            d[8..12].copy_from_slice(&len.to_le_bytes());
            d[12..14].copy_from_slice(&flags.to_le_bytes());
            d[14..16].copy_from_slice(&(base + i as u16 + 1).to_le_bytes());
            ram.write_slice(
                &d,
                GuestAddress(translate(desc + u64::from(base + i as u16) * 16)),
            )
            .unwrap();
        }
        let mut h = Vec::new();
        h.extend(kind.to_le_bytes());
        h.extend(0u32.to_le_bytes());
        h.extend(sector.to_le_bytes());
        ram.write_slice(&h, GuestAddress(translate(head))).unwrap();
        ram.write_obj(
            Le16::from(base),
            GuestAddress(translate(avail + 4 + 2 * u64::from(n))),
        )
        .unwrap();
        ram.write_obj(Le16::from(n + 1), GuestAddress(translate(avail + 2)))
            .unwrap();
    };

    request(0, 0, 2);
    write32(&mut mmio, 0x050, 0);
    let used_index = |ram: &GuestMemory| -> u16 {
        ram.read_obj::<Le16>(GuestAddress(rings_pa + 0x2002))
            .unwrap()
            .to_native()
    };
    assert_eq!(used_index(&ram), 1);
    let mut sector = vec![0u8; 512];
    ram.read_slice(&mut sector, GuestAddress(data_pa)).unwrap();
    let expect: Vec<u8> = (0..512).map(|j| ((2 * 512 + j) % 251) as u8).collect();
    assert_eq!(sector, expect);
    assert_eq!(
        ram.read_obj::<u8>(GuestAddress(header_pa + 0x80)).unwrap(),
        0
    );

    ram.write_slice(&[0x77; 512], GuestAddress(data_pa))
        .unwrap();
    request(1, 1, 5);
    write32(&mut mmio, 0x050, 0);
    assert_eq!(used_index(&ram), 2);
    assert_eq!(&content.lock()[5 * 512..6 * 512], &[0x77; 512][..]);
    assert!(*irq.level.lock());
    // Every access was translated: no error.
    assert_eq!(rig.read(reg::ERROR), 0);
}

/// Card Z24 (I9): the streams that the boot stage leaves translating come
/// up enabled, with translate and their TTBR 0, at every power-on, so that
/// m1n1's `dart_init` with the tables kept and Linux's locked path read
/// the tables that are there. The lock is the software's: m1n1 sets it,
/// and a reset clears it with everything else but the boot streams.
#[test]
fn the_boot_streams_translate_at_every_power_on_and_the_lock_is_the_softwares() {
    let mut rig = Rig::new(true);
    rig.ram
        .write_obj(0x600d_f00du32, GuestAddress(DATA))
        .unwrap();
    rig.map(IOVA, DATA, 0);
    assert_eq!(rig.window_read(IOVA), 0, "no stream before the boot stage");
    rig.dart.set_boot_streams(&[(0, ttbr(L1)), (4, ttbr(L1))]);
    assert_eq!(rig.read(reg::STREAMS_ENABLE), 0b1_0001);
    for sid in [0u64, 4] {
        assert_eq!(rig.read(reg::TCR + 4 * sid), TCR_TRANSLATE);
        assert_eq!(
            rig.read(reg::TTBR + 16 * sid),
            TTBR_VALID | (L1 >> 12) as u32
        );
        assert_eq!(rig.read(reg::TTBR + 16 * sid + 4), 0);
    }
    assert_eq!(rig.read(reg::CONFIG) & CONFIG_LOCK, 0);
    assert_eq!(
        rig.window_read(IOVA),
        0x600d_f00d,
        "the window loads at once"
    );
    assert_eq!(rig.dart.translate(4, IOVA + 8, true), Ok(DATA + 8));
    // m1n1 locks it (`dart_lock_adt`): Linux's writes of the TTBRs and
    // the TCRs are lost, and the tables stay what the boot stage made.
    rig.write(reg::CONFIG, CONFIG_LOCK);
    rig.write(reg::TTBR, 0);
    rig.write(reg::TCR, 0);
    assert_eq!(rig.read(reg::TTBR), TTBR_VALID | (L1 >> 12) as u32);
    assert_eq!(rig.read(reg::TCR), TCR_TRANSLATE);
    // A reset unlocks it and gives the boot streams back.
    rig.dart.reset().unwrap();
    assert_eq!(rig.read(reg::CONFIG) & CONFIG_LOCK, 0);
    assert_eq!(rig.read(reg::STREAMS_ENABLE), 0b1_0001);
    assert_eq!(rig.read(reg::TTBR + 16 * 4), TTBR_VALID | (L1 >> 12) as u32);
    // An entry of the helpers is the one the walk reads.
    assert_eq!(pte(DATA) & PTE_VALID, PTE_VALID);
    assert_eq!(
        indices(IOVA),
        (
            ((IOVA >> 25) & 0x7ff) as usize,
            ((IOVA >> 14) & 0x7ff) as usize
        )
    );
}

/// Card MC6y (stop Y2): a stream that STREAMS_ENABLE says from power-on
/// translates as soon as the software gives it tables and sets translate
/// in its TCR, with no write of STREAMS_ENABLE. Its TCR still decides, a
/// reset gives the same state back, and the software can clear the bit.
#[test]
fn a_stream_enabled_at_power_on_translates_once_its_tcr_says_translate() {
    let mut rig = Rig::new(true);
    rig.ram
        .write_obj(0x0c0f_fee5u32, GuestAddress(DATA))
        .unwrap();
    rig.map(IOVA, DATA, 0);
    assert_eq!(rig.read(reg::STREAMS_ENABLE), 0);
    rig.dart.set_streams_enabled_at_power_on(0b1001);
    assert_eq!(rig.read(reg::STREAMS_ENABLE), 0b1001);
    assert_eq!(rig.read(reg::TCR), 0);
    assert_eq!(rig.window_read(IOVA), 0, "enabled, but its TCR is 0");

    rig.write(reg::TTBR, ttbr(L1));
    rig.write(reg::TCR, TCR_TRANSLATE);
    rig.invalidate(0b1);
    assert_eq!(rig.window_read(IOVA), 0x0c0f_fee5);
    // A stream that the register does not say stays off with the same
    // tables and TCR.
    rig.write(reg::TTBR + 16, ttbr(L1));
    rig.write(reg::TCR + 4, TCR_TRANSLATE);
    assert!(rig.dart.translate(1, IOVA, false).is_err());
    assert_eq!(rig.dart.translate(3, IOVA, false), Err(Fault::NoTtbr));

    rig.dart.reset().unwrap();
    assert_eq!(rig.read(reg::STREAMS_ENABLE), 0b1001);
    assert_eq!(rig.read(reg::TCR), 0);
    assert_eq!(rig.window_read(IOVA), 0);
    rig.write(reg::STREAMS_ENABLE, 0);
    assert_eq!(rig.read(reg::STREAMS_ENABLE), 0);
}

/// Card MC6y (stop Y2): a device that goes through the tables as they
/// are reaches a page that the software mapped with no invalidation,
/// where the window still has the TLB of before. An access crosses pages
/// by their own translations, and a page that does not translate is in
/// the error register.
#[test]
fn a_dma_through_the_tables_sees_a_mapping_that_no_invalidation_followed() {
    let mut rig = Rig::new(true);
    rig.write(reg::STREAMS_ENABLE, 1);
    rig.write(reg::TTBR, ttbr(L1));
    rig.write(reg::TCR, TCR_TRANSLATE);
    rig.invalidate(1);
    // Mapped after the invalidation: two bus pages onto one page of RAM
    // each, in the other order.
    rig.map(IOVA, DATA + PAGE, 0);
    rig.map(IOVA + PAGE, DATA, 0);
    assert_eq!(rig.window_read(IOVA), 0, "the window has the old TLB");

    let text = *b"across two pages";
    assert!(rig.dart.dma_write(0, IOVA + PAGE - 6, &text));
    let mut tail = [0u8; 6];
    rig.ram
        .read_slice(&mut tail, GuestAddress(DATA + 2 * PAGE - 6))
        .unwrap();
    assert_eq!(&tail, b"across");
    let mut head = [0u8; 10];
    rig.ram.read_slice(&mut head, GuestAddress(DATA)).unwrap();
    assert_eq!(&head, b" two pages");
    let mut back = [0u8; 16];
    assert!(rig.dart.dma_read(0, IOVA + PAGE - 6, &mut back));
    assert_eq!(back, text);
    assert_eq!(rig.read(reg::ERROR), 0);
    assert!(!rig.level());

    // The page after the two is not mapped: the read stops there.
    let mut past = [0u8; 8];
    assert!(!rig.dart.dma_read(0, IOVA + 2 * PAGE - 4, &mut past));
    assert_eq!(&past[..4], &[0; 4], "the mapped part was read: zeros");
    let error = rig.read(reg::ERROR);
    assert_ne!(error & ERROR_FLAG, 0);
    assert_eq!(rig.read(reg::ERROR_ADDR_LO), (IOVA + 2 * PAGE) as u32);
    assert!(rig.level());
    rig.write(reg::ERROR, error);
    // A stream that is off reaches nothing.
    assert!(!rig.dart.dma_write(2, IOVA, &text));
    assert_ne!(rig.read(reg::ERROR) & ERROR_FLAG, 0);
}

/// Stop G167 (card #2973): the display goes on reading through the tables
/// that its stream had when the driver takes them away, by the TTBRs or by
/// the enable bit, with no DART error. The tables are read as they are
/// now, new ones take their place, and a device read still faults. A
/// snapshot carries them and a reset forgets them.
#[test]
fn the_display_reads_through_the_tables_that_its_stream_had_last() {
    let mut rig = Rig::new(false);
    rig.linux_reset();
    rig.map(IOVA, DATA, 0);
    rig.ram.write_obj(0x5a5au32, GuestAddress(DATA)).unwrap();
    let mut bytes = [0u8; 4];
    assert!(!rig.dart.display_read(0, IOVA, &mut bytes), "no tables yet");
    let error = rig.read(reg::ERROR);
    rig.write(reg::ERROR, error);
    rig.translate(0);
    assert!(rig.dart.display_read(0, IOVA, &mut bytes));

    let shown = |rig: &Rig| {
        let mut bytes = [0u8; 4];
        rig.dart
            .display_read(0, IOVA, &mut bytes)
            .then(|| u32::from_le_bytes(bytes))
    };
    for n in 0..TTBRS as u64 {
        rig.write(reg::TTBR + 4 * n, 0);
    }
    rig.write(reg::TCR, 0);
    assert_eq!(shown(&rig), Some(0x5a5a), "the tables are gone");
    let saved = rig.dart.save_state().unwrap();
    rig.dart.reset().unwrap();
    assert_eq!(shown(&rig), None);
    rig.dart.restore_state(&saved).unwrap();
    assert_eq!(shown(&rig), Some(0x5a5a));
    rig.map(IOVA, DATA + PAGE, 0);
    rig.ram.write_obj(7u32, GuestAddress(DATA + PAGE)).unwrap();
    assert_eq!(shown(&rig), Some(7), "the tables of now");
    rig.unmap(IOVA);
    assert_eq!(shown(&rig), None);
    assert_eq!(rig.read(reg::ERROR), 0, "the DART is off");

    rig.map(IOVA, DATA, 0);
    rig.translate(0);
    rig.write(reg::STREAMS_ENABLE, 0);
    assert_eq!(shown(&rig), Some(0x5a5a), "the stream is off");
    assert!(!rig.dart.dma_read(0, IOVA, &mut bytes), "a device");
    assert_ne!(rig.read(reg::ERROR) & ERROR_FLAG, 0);
}

/// Note N1 of the review of card #2973: a stream that translated and is
/// then in bypass has no tables either, and the display reads the bus
/// address itself, not the page of the tables it had.
#[test]
fn the_display_reads_a_stream_in_bypass_without_the_tables_it_had() {
    let mut rig = Rig::new(true);
    rig.linux_reset();
    rig.map(IOVA, DATA, 0);
    rig.ram.write_obj(1u32, GuestAddress(DATA)).unwrap();
    rig.ram.write_obj(2u32, GuestAddress(DATA + PAGE)).unwrap();
    rig.translate(0);
    let shown = |rig: &Rig, iova| {
        let mut bytes = [0u8; 4];
        rig.dart
            .display_read(0, iova, &mut bytes)
            .then(|| u32::from_le_bytes(bytes))
    };
    assert_eq!(shown(&rig, IOVA), Some(1));
    assert_eq!(
        shown(&rig, DATA + PAGE),
        None,
        "the tables map no such page"
    );
    // Card #3178: the host's read is no DART error, the display's own is.
    assert_eq!(rig.read(reg::ERROR) & ERROR_FLAG, 0);
    assert!(rig.dart.display_fetch(0, IOVA, PAGE));
    assert_eq!(rig.read(reg::ERROR) & ERROR_FLAG, 0);
    assert!(!rig.dart.display_fetch(0, IOVA, PAGE + 1));
    assert_ne!(rig.read(reg::ERROR) & ERROR_FLAG, 0);

    rig.write(reg::TCR, TCR_BYPASS);
    assert_eq!(shown(&rig, DATA + PAGE), Some(2), "in bypass");
    rig.write(reg::TCR, 0);
    assert_eq!(shown(&rig, IOVA), Some(1), "off again: the tables it had");
}

/// Card #2757 (MC6v): the four REMAP registers map each stream to itself
/// at reset, keep a write until the lock, and a reset and a snapshot
/// carry them.
#[test]
fn the_remap_registers_map_each_stream_to_itself_at_reset() {
    let mut rig = Rig::new(true);
    let reset = [0x0302_0100, 0x0706_0504, 0x0b0a_0908, 0x0f0e_0d0c];
    for (n, value) in reset.into_iter().enumerate() {
        assert_eq!(remap_reset(n), value);
        assert_eq!(rig.read(reg::REMAP + 4 * n as u64), value, "REMAP {n}");
    }
    // The register after the last is none of them.
    assert_eq!(rig.read(reg::REMAP + 4 * REMAPS as u64), 0);

    rig.write(reg::REMAP, 0x0302_0105);
    assert_eq!(rig.read(reg::REMAP), 0x0302_0105);
    assert_eq!(rig.read(reg::REMAP + 4), reset[1]);
    let saved = rig.dart.save_state().unwrap();

    // The lock holds the registers, as it holds the TCRs and the TTBRs.
    rig.write(reg::CONFIG, CONFIG_LOCK);
    rig.write(reg::REMAP, 0);
    assert_eq!(rig.read(reg::REMAP), 0x0302_0105);

    rig.dart.reset().unwrap();
    assert_eq!(rig.read(reg::REMAP), reset[0]);
    rig.dart.restore_state(&saved).unwrap();
    assert_eq!(rig.read(reg::REMAP), 0x0302_0105);

    // A snapshot from before the registers restores the reset values.
    let mut old: serde_json::Value = serde_json::from_slice(&saved).unwrap();
    old.as_object_mut().unwrap().remove("remap").unwrap();
    rig.dart
        .restore_state(&serde_json::to_vec(&old).unwrap())
        .unwrap();
    assert_eq!(rig.read(reg::REMAP), reset[0]);
}

/// Card #2804 (YC7 of MC16): a stream that the boot stage leaves mapped
/// to another one reads so in its byte of the REMAP registers after every
/// power-on, and the other streams stay mapped to themselves. The stream
/// numbers are made up: a machine takes them from the `remap` of the
/// DART's node in the user's tree.
#[test]
fn a_boot_remap_is_in_the_remap_registers_at_every_power_on() {
    let mut rig = Rig::new(true);
    rig.dart.set_boot_remaps(&[(6, 1), (9, 0)]);
    assert_eq!(rig.read(reg::REMAP), remap_reset(0));
    assert_eq!(rig.read(reg::REMAP + 4), 0x0701_0504, "stream 6 to 1");
    assert_eq!(rig.read(reg::REMAP + 8), 0x0b0a_0008, "stream 9 to 0");
    assert_eq!(rig.read(reg::REMAP + 12), remap_reset(3));

    // The software may change them, and a reset gives the boot's back.
    rig.write(reg::REMAP + 4, remap_reset(1));
    assert_eq!(rig.read(reg::REMAP + 4), remap_reset(1));
    rig.dart.reset().unwrap();
    assert_eq!(rig.read(reg::REMAP + 4), 0x0701_0504);
    assert_eq!(rig.read(reg::REMAP + 8), 0x0b0a_0008);

    // A snapshot carries what the registers hold.
    let saved = rig.dart.save_state().unwrap();
    rig.write(reg::REMAP + 8, remap_reset(2));
    rig.dart.restore_state(&saved).unwrap();
    assert_eq!(rig.read(reg::REMAP + 8), 0x0b0a_0008);
}

/// Card #2757: PARAMS1 of a DART with access region protection, which the
/// macOS 13.5 kernel compares with the tree's `dart-options` (TR).
#[test]
fn params1_says_access_region_protection_only_on_a_dart_that_has_it() {
    let mut rig = Rig::new(true);
    let page = PAGE_SHIFT << PARAMS1_PAGE_SHIFT;
    assert_eq!(rig.read(reg::PARAMS1), page);
    rig.dart.set_access_region_protection();
    assert_eq!(
        rig.read(reg::PARAMS1),
        page | PARAMS1_ACCESS_REGION_PROTECTION
    );
    // The register is read-only, and a reset keeps what the DART is.
    rig.write(reg::PARAMS1, 0);
    rig.dart.reset().unwrap();
    assert_eq!(
        rig.read(reg::PARAMS1),
        page | PARAMS1_ACCESS_REGION_PROTECTION
    );
}

/// Card #2768: PARAMS2 of a DART with an address filter says the count of
/// the filter's slices, which the macOS 13.5 kernel compares with the
/// entries of the tree's filter data (TR).
#[test]
fn params2_says_the_slices_of_the_address_filter_only_on_a_dart_that_has_one() {
    let mut rig = Rig::new(true);
    assert_eq!(rig.read(reg::PARAMS2), PARAMS2_BYPASS, "no filter");
    rig.dart.set_filter_slices(9);
    assert_eq!(
        rig.read(reg::PARAMS2),
        PARAMS2_BYPASS | 9 << PARAMS2_FILTER_SLICES_SHIFT
    );
    // The register is read-only, and a reset keeps what the DART is.
    rig.write(reg::PARAMS2, 0);
    rig.dart.reset().unwrap();
    assert_eq!(
        rig.read(reg::PARAMS2),
        PARAMS2_BYPASS | 9 << PARAMS2_FILTER_SLICES_SHIFT
    );
    // Without bypass the count stands alone.
    let mut rig = Rig::new(false);
    rig.dart.set_filter_slices(1);
    assert_eq!(rig.read(reg::PARAMS2), 1 << PARAMS2_FILTER_SLICES_SHIFT);
}

/// Card #2775: PARAMS2 says the lock of CONFIG on a DART that is told so,
/// and the two locks that the macOS 13.5 kernel compares on a DART with an
/// address filter are equal at reset.
#[test]
fn params2_says_the_lock_of_config_only_on_a_dart_that_is_told_so() {
    let mut rig = Rig::new(true);
    assert_eq!(rig.read(reg::PARAMS2) & PARAMS2_LOCK, 0);
    rig.dart.set_lock();
    rig.dart.set_filter_slices(2);
    let params2 = PARAMS2_BYPASS | PARAMS2_LOCK | 2 << PARAMS2_FILTER_SLICES_SHIFT;
    assert_eq!(rig.read(reg::PARAMS2), params2);
    // CONFIG not locked, and the lock of the filter (0xf0) reading 0.
    assert_eq!(rig.read(reg::CONFIG) & CONFIG_LOCK, 0);
    assert_eq!(rig.read(0xf0) & 1, 0);
    // A reset keeps what the DART is, and the lock is the software's.
    rig.write(reg::CONFIG, CONFIG_LOCK);
    assert_eq!(rig.read(reg::CONFIG) & CONFIG_LOCK, CONFIG_LOCK);
    rig.dart.reset().unwrap();
    assert_eq!(rig.read(reg::PARAMS2), params2);
    assert_eq!(rig.read(reg::CONFIG) & CONFIG_LOCK, 0);
    // The bit without a filter and without bypass.
    let mut rig = Rig::new(false);
    rig.dart.set_lock();
    assert_eq!(rig.read(reg::PARAMS2), PARAMS2_LOCK);
}

/// Card #2775: the first word of an SMMU block says the state that the
/// macOS 13.5 kernel compares with the lock of the node's DARTs, and the
/// block keeps no write.
#[test]
fn an_idle_smmu_reads_its_state_word_and_keeps_no_write() {
    let mut smmu = IdleSmmu;
    let mut word = [0u8; 4];
    smmu.read(0, &mut word);
    assert_eq!(u32::from_le_bytes(word), SMMU_STATE);
    smmu.write(0, &0u32.to_le_bytes());
    smmu.write(0x20, &0x5a5a_0001u32.to_le_bytes());
    smmu.read(0, &mut word);
    assert_eq!(u32::from_le_bytes(word), SMMU_STATE);
    smmu.read(0x20, &mut word);
    assert_eq!(u32::from_le_bytes(word), 0);
    // A byte of the word, and a read of 8 bytes.
    let mut byte = [0u8; 1];
    smmu.read(2, &mut byte);
    assert_eq!(byte[0], (SMMU_STATE >> 16) as u8);
    let mut wide = [0xffu8; 8];
    smmu.read(0, &mut wide);
    assert_eq!(u64::from_le_bytes(wide), u64::from(SMMU_STATE));
}
