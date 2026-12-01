//! The virtio-mmio transport against VIRTIO 1.2 §4.2: a block device behind
//! it, driven as a version 2 driver does (§4.2.3).

use vm_memory::{Bytes, GuestAddress, Le16, Le32};

use super::*;
use crate::Resettable;
use crate::virtio::block::Block;
use crate::virtio::testing::{MemDisk, RecIrq};

const DESC: u64 = 0x10000;
const DRIVER: u64 = 0x11000;
const DEVICE: u64 = 0x12000;
const DATA: u64 = 0x13000;
const HDR: u64 = 0x14000;
const QUEUE_SIZE: u32 = 8;

struct Guest {
    mmio: VirtioMmio,
    mem: GuestMemory,
    irq: Arc<RecIrq>,
}

impl Guest {
    fn new() -> Self {
        let mem = GuestMemory::from_ranges(&[(GuestAddress(0), 1 << 20)]).unwrap();
        let irq = Arc::new(RecIrq::default());
        let block = Block::new("virtio-blk@mmio", Box::new(MemDisk::new(64 * 1024)));
        let mmio = VirtioMmio::new("virtio0", Box::new(block), mem.clone(), irq.clone());
        Self { mmio, mem, irq }
    }

    fn read32(&mut self, offset: u64) -> u32 {
        let mut bytes = [0u8; 4];
        self.mmio.read(offset, &mut bytes);
        u32::from_le_bytes(bytes)
    }

    fn write32(&mut self, offset: u64, value: u32) {
        self.mmio.write(offset, &value.to_le_bytes());
    }

    fn features(&mut self) -> u64 {
        self.write32(reg::DEVICE_FEATURES_SEL, 0);
        let low = self.read32(reg::DEVICE_FEATURES);
        self.write32(reg::DEVICE_FEATURES_SEL, 1);
        let high = self.read32(reg::DEVICE_FEATURES);
        (u64::from(high) << 32) | u64::from(low)
    }

    /// ACKNOWLEDGE, DRIVER, the features, and FEATURES_OK: the status that
    /// the device leaves (§3.1.1).
    fn negotiate(&mut self, features: u64) -> u32 {
        self.write32(reg::STATUS, 1);
        self.write32(reg::STATUS, 3);
        self.write32(reg::DRIVER_FEATURES_SEL, 0);
        self.write32(reg::DRIVER_FEATURES, features as u32);
        self.write32(reg::DRIVER_FEATURES_SEL, 1);
        self.write32(reg::DRIVER_FEATURES, (features >> 32) as u32);
        self.write32(reg::STATUS, 0xb);
        self.read32(reg::STATUS)
    }

    /// Queue 0 as §4.2.3.2 sets it up, then DRIVER_OK.
    fn setup_queue(&mut self) {
        self.write32(reg::QUEUE_SEL, 0);
        assert_eq!(self.read32(reg::QUEUE_READY), 0);
        assert_eq!(self.read32(reg::QUEUE_NUM_MAX), 256);
        self.write32(reg::QUEUE_NUM, QUEUE_SIZE);
        for (low, address) in [
            (reg::QUEUE_DESC_LOW, DESC),
            (reg::QUEUE_DRIVER_LOW, DRIVER),
            (reg::QUEUE_DEVICE_LOW, DEVICE),
        ] {
            self.write32(low, address as u32);
            self.write32(low + 4, (address >> 32) as u32);
        }
        self.write32(reg::QUEUE_READY, 1);
        self.write32(reg::STATUS, 0xf);
    }

    /// A read of `sector` as descriptors 0 to 2, and a kick of queue 0.
    fn read_sector(&mut self, sector: u64) {
        for (i, (address, len, flags)) in [(HDR, 16u32, 1u16), (DATA, 512, 3), (DATA + 0x800, 1, 2)]
            .into_iter()
            .enumerate()
        {
            let mut desc = [0u8; 16];
            desc[0..8].copy_from_slice(&address.to_le_bytes());
            desc[8..12].copy_from_slice(&len.to_le_bytes());
            desc[12..14].copy_from_slice(&flags.to_le_bytes());
            desc[14..16].copy_from_slice(&(i as u16 + 1).to_le_bytes());
            self.mem
                .write_slice(&desc, GuestAddress(DESC + i as u64 * 16))
                .unwrap();
        }
        let mut header = Vec::new();
        header.extend(0u32.to_le_bytes());
        header.extend(0u32.to_le_bytes());
        header.extend(sector.to_le_bytes());
        self.mem.write_slice(&header, GuestAddress(HDR)).unwrap();
        self.mem
            .write_obj(Le16::from(0), GuestAddress(DRIVER + 4))
            .unwrap();
        self.mem
            .write_obj(Le16::from(1), GuestAddress(DRIVER + 2))
            .unwrap();
        self.write32(reg::QUEUE_NOTIFY, 0);
    }

    fn used_index(&self) -> u16 {
        self.mem
            .read_obj::<Le16>(GuestAddress(DEVICE + 2))
            .unwrap()
            .to_native()
    }
}

#[test]
fn the_identity_registers_read_as_a_version_2_device() {
    let mut g = Guest::new();
    assert_eq!(g.read32(reg::MAGIC), 0x7472_6976);
    assert_eq!(g.read32(reg::VERSION), 2);
    assert_eq!(g.read32(reg::DEVICE_ID), 2);
    assert_eq!(g.read32(reg::VENDOR_ID), VENDOR);
    assert_ne!(g.features() & F_VERSION_1, 0);
    // No shared memory region, and no queue past the device's one.
    assert_eq!(g.read32(reg::SHM_LEN_LOW), u32::MAX);
    assert_eq!(g.read32(reg::SHM_LEN_HIGH), u32::MAX);
    g.write32(reg::QUEUE_SEL, 1);
    assert_eq!(g.read32(reg::QUEUE_NUM_MAX), 0);
    // A register takes 4-byte accesses only.
    let mut narrow = [0xffu8; 2];
    g.mmio.read(reg::MAGIC, &mut narrow);
    assert_eq!(narrow, [0, 0]);
    let mut unaligned = [0xffu8; 4];
    g.mmio.read(reg::MAGIC + 2, &mut unaligned);
    assert_eq!(unaligned, [0; 4]);
}

#[test]
fn the_device_configuration_is_at_0x100_in_any_width() {
    let mut g = Guest::new();
    // virtio-blk's capacity in sectors: 64 KiB is 128.
    let mut capacity = [0u8; 8];
    g.mmio.read(reg::CONFIG, &mut capacity);
    assert_eq!(u64::from_le_bytes(capacity), 128);
    let mut byte = [0u8; 1];
    g.mmio.read(reg::CONFIG, &mut byte);
    assert_eq!(byte, [128]);
    assert_eq!(g.read32(reg::CONFIG_GENERATION), 0);
}

#[test]
fn features_ok_needs_version_1_and_nothing_the_device_lacks() {
    let mut g = Guest::new();
    let offered = g.features();
    assert_eq!(g.negotiate(offered & !F_VERSION_1) & 8, 0);
    g.write32(reg::STATUS, 0);
    assert_eq!(g.negotiate(offered | (1 << 63)) & 8, 0);
    g.write32(reg::STATUS, 0);
    assert_eq!(g.negotiate(offered), 0xb);
    // The set is fixed once accepted.
    g.write32(reg::DRIVER_FEATURES_SEL, 0);
    g.write32(reg::DRIVER_FEATURES, 0);
    assert_eq!(g.read32(reg::STATUS), 0xb);
}

#[test]
fn a_read_request_completes_and_raises_the_line_until_acknowledged() {
    let mut g = Guest::new();
    let offered = g.features();
    g.negotiate(offered);
    g.setup_queue();
    assert_eq!(g.read32(reg::STATUS), 0xf);
    assert_eq!(g.read32(reg::QUEUE_READY), 1);
    g.read_sector(3);
    assert_eq!(g.used_index(), 1);
    let len = g
        .mem
        .read_obj::<Le32>(GuestAddress(DEVICE + 8))
        .unwrap()
        .to_native();
    assert_eq!(len, 513);
    let mut data = vec![0u8; 512];
    g.mem.read_slice(&mut data, GuestAddress(DATA)).unwrap();
    let expect: Vec<u8> = (0..512).map(|j| ((3 * 512 + j) % 251) as u8).collect();
    assert_eq!(data, expect);
    let status: u8 = g.mem.read_obj(GuestAddress(DATA + 0x800)).unwrap();
    assert_eq!(status, 0);
    // The used buffer bit, with the line high until the driver acks it.
    assert_eq!(g.read32(reg::INTERRUPT_STATUS), 1);
    assert!(*g.irq.level.lock());
    g.write32(reg::INTERRUPT_ACK, 1);
    assert_eq!(g.read32(reg::INTERRUPT_STATUS), 0);
    assert!(!*g.irq.level.lock());
}

#[test]
fn a_ready_queue_keeps_its_registers() {
    let mut g = Guest::new();
    let offered = g.features();
    g.negotiate(offered);
    g.setup_queue();
    g.write32(reg::QUEUE_NUM, 4);
    g.write32(reg::QUEUE_DESC_LOW, 0x5000);
    assert_eq!(g.read32(reg::QUEUE_DESC_LOW), DESC as u32);
    g.read_sector(1);
    assert_eq!(g.used_index(), 1);
}

#[test]
fn queue_num_takes_a_power_of_two_up_to_the_maximum() {
    let mut g = Guest::new();
    g.write32(reg::QUEUE_SEL, 0);
    g.write32(reg::QUEUE_NUM, 6);
    g.write32(reg::QUEUE_NUM, 512);
    g.write32(reg::QUEUE_NUM, 16);
    assert_eq!(g.mmio.queues[0].size, 16);
}

#[test]
fn status_zero_and_a_machine_reset_return_to_power_on() {
    for machine in [false, true] {
        let mut g = Guest::new();
        let offered = g.features();
        g.negotiate(offered);
        g.setup_queue();
        g.read_sector(0);
        assert!(*g.irq.level.lock());
        if machine {
            g.mmio.reset().unwrap();
        } else {
            g.write32(reg::STATUS, 0);
        }
        assert_eq!(g.read32(reg::STATUS), 0);
        assert_eq!(g.read32(reg::INTERRUPT_STATUS), 0);
        assert!(!*g.irq.level.lock());
        g.write32(reg::QUEUE_SEL, 0);
        assert_eq!(g.read32(reg::QUEUE_READY), 0);
        assert_eq!(g.read32(reg::QUEUE_DESC_LOW), 0);
        // A kick before the next DRIVER_OK reaches no device.
        g.write32(reg::QUEUE_NOTIFY, 0);
        assert_eq!(g.read32(reg::INTERRUPT_STATUS), 0);
        // And the driver can start again.
        g.negotiate(offered);
        g.setup_queue();
        g.mem
            .write_obj(Le16::from(0), GuestAddress(DEVICE + 2))
            .unwrap();
        g.read_sector(2);
        assert_eq!(g.used_index(), 1);
    }
}

#[test]
fn a_handle_of_an_earlier_activation_raises_nothing() {
    let mut g = Guest::new();
    let stale: Arc<dyn VirtioInterrupt> = Arc::new(Handle(g.mmio.int.clone(), 0));
    g.write32(reg::STATUS, 0);
    stale.notify_queue(0);
    stale.notify_config();
    assert_eq!(g.read32(reg::INTERRUPT_STATUS), 0);
    assert_eq!(g.read32(reg::CONFIG_GENERATION), 0);
    let current: Arc<dyn VirtioInterrupt> =
        Arc::new(Handle(g.mmio.int.clone(), g.mmio.int.lock().epoch));
    current.notify_config();
    assert_eq!(g.read32(reg::INTERRUPT_STATUS), 2);
    assert_eq!(g.read32(reg::CONFIG_GENERATION), 1);
}

/// Card Z5 of phase asahi: a snapshot of the transport and its device. A
/// request completes, the state is saved with its interrupt pending, the
/// transport is reset to power-on, and the restore brings back the status,
/// the queue, the pending interrupt and the device's queue indices: the
/// next request of the driver completes as the second one.
#[test]
fn a_snapshot_brings_back_the_registers_the_interrupt_and_the_queue_indices() {
    let mut g = Guest::new();
    let offered = g.features();
    g.negotiate(offered);
    g.setup_queue();
    g.read_sector(3);
    assert_eq!(g.used_index(), 1);
    let saved = g.mmio.save_state().unwrap();
    assert_eq!(g.mmio.state_id(), "virtio-mmio/virtio0");

    Resettable::reset(&mut g.mmio).unwrap();
    assert_eq!(g.read32(reg::STATUS), 0);
    assert!(!*g.irq.level.lock());

    g.mmio.restore_state(&saved).unwrap();
    assert_eq!(g.read32(reg::STATUS), 0xf);
    assert_eq!(g.read32(reg::QUEUE_READY), 1);
    assert_eq!(g.read32(reg::QUEUE_DESC_LOW), DESC as u32);
    assert_eq!(g.read32(reg::INTERRUPT_STATUS), 1);
    assert!(*g.irq.level.lock(), "the pending interrupt raises the line");
    g.write32(reg::INTERRUPT_ACK, 1);
    // The second request: the same descriptors in ring slot 1.
    g.mem
        .write_obj(Le16::from(0), GuestAddress(DRIVER + 6))
        .unwrap();
    g.mem
        .write_obj(Le16::from(2), GuestAddress(DRIVER + 2))
        .unwrap();
    g.write32(reg::QUEUE_NOTIFY, 0);
    assert_eq!(
        g.used_index(),
        2,
        "the device went on from the saved indices"
    );
    // A state of another device is refused.
    let mut other = Guest::new();
    let mut bad: serde_json::Value = serde_json::from_slice(&saved).unwrap();
    bad["queues"] = serde_json::json!([]);
    assert!(
        other
            .mmio
            .restore_state(&serde_json::to_vec(&bad).unwrap())
            .is_err()
    );
}

// Card Z9 of phase asahi: a device behind an IOMMU.
#[test]
fn a_transport_behind_an_iommu_offers_access_platform_and_keeps_it_from_the_device() {
    let mut g = Guest::new();
    assert_eq!(g.features() & F_ACCESS_PLATFORM, 0);
    // A driver that asks for it from a plain transport is refused.
    assert_eq!(g.negotiate(F_VERSION_1 | F_ACCESS_PLATFORM) & 8, 0);

    let mut g = Guest::new();
    let block = Block::new("virtio-blk@mmio", Box::new(MemDisk::new(64 * 1024)));
    g.mmio = VirtioMmio::new("virtio0", Box::new(block), g.mem.clone(), g.irq.clone())
        .with_access_platform();
    let offered = g.features();
    assert_ne!(offered & F_ACCESS_PLATFORM, 0);
    assert_ne!(offered & F_VERSION_1, 0);
    assert_eq!(g.negotiate(F_VERSION_1 | F_ACCESS_PLATFORM) & 8, 8);
    // The device's own features are the same as on a plain transport, and
    // it serves a request as before.
    assert_eq!(offered & !F_ACCESS_PLATFORM, Guest::new().features());
    g.setup_queue();
    g.read_sector(1);
    assert_eq!(g.used_index(), 1);
    assert_eq!(
        g.mem.read_obj::<u8>(GuestAddress(DATA)).unwrap(),
        (512 % 251) as u8
    );
}
