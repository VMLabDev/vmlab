//! The lock block of card #2684 on a made-up layout: no value of the
//! reading is needed to show the behaviour.

use super::*;

/// A made-up layout: three planes 0x1000 apart, and every register at
/// an offset and with a mask of our own.
const LAYOUT: Layout = Layout {
    aperture_count: 1,
    aperture_phys_addr: 0x3_0000_0000,
    aperture_size: 0x3100,
    plane_count: 3,
    plane_stride: 0x1000,
    broadcast: Field {
        offset: 0x3008,
        mask: 0x3,
        value: 0x2,
    },
    cache_status: Field {
        offset: 0x200,
        mask: 0x0f,
        value: 0x5,
    },
    lower_limit: Field {
        offset: 0x100,
        mask: 0xffff,
        value: 0,
    },
    upper_limit: Field {
        offset: 0x104,
        mask: 0xffff,
        value: 0,
    },
    enable: Field {
        offset: 0x108,
        mask: 0x2,
        value: 0x2,
    },
    lock: Field {
        offset: 0x10c,
        mask: 0x4,
        value: 0x4,
    },
    page_size_shift: 12,
};

fn read32(block: &mut AmccLock, offset: u64) -> u32 {
    let mut data = [0; 4];
    block.read(offset, &mut data);
    u32::from_le_bytes(data)
}

fn write32(block: &mut AmccLock, offset: u64, value: u32) {
    block.write(offset, &value.to_le_bytes());
}

#[test]
fn the_ctrr_registers_of_each_plane_keep_what_is_written() {
    let mut block = AmccLock::new(LAYOUT);
    assert_eq!(block.size(), 0x3100);
    for plane in 0..3u64 {
        let base = plane * 0x1000;
        write32(&mut block, base + 0x100, 0x10 + plane as u32);
        write32(&mut block, base + 0x104, 0x20 + plane as u32);
        write32(&mut block, base + 0x108, 0x2);
    }
    for plane in 0..3u64 {
        let base = plane * 0x1000;
        assert_eq!(read32(&mut block, base + 0x100), 0x10 + plane as u32);
        assert_eq!(read32(&mut block, base + 0x104), 0x20 + plane as u32);
        assert_eq!(read32(&mut block, base + 0x108), 0x2);
        assert!(!block.locked(plane as usize));
    }
    // An access of 8 bytes is two registers, low first.
    block.write(0x1100, &0x0000_0077_0000_0066u64.to_le_bytes());
    let mut data = [0; 8];
    block.read(0x1100, &mut data);
    assert_eq!(u64::from_le_bytes(data), 0x0000_0077_0000_0066);
    // A byte write merges into the register.
    block.write(0x2101, &[0xab]);
    assert_eq!(read32(&mut block, 0x2100), 0xab12);
}

#[test]
fn the_lock_value_makes_the_planes_ctrr_registers_read_only() {
    let mut block = AmccLock::new(LAYOUT);
    write32(&mut block, 0x1100, 0x40);
    write32(&mut block, 0x1104, 0x80);
    write32(&mut block, 0x1108, 0x2);
    // A value without the lock bit under the mask does not lock.
    write32(&mut block, 0x110c, 0x1);
    assert!(!block.locked(1));
    write32(&mut block, 0x110c, 0x4);
    assert!(block.locked(1));
    write32(&mut block, 0x1100, 0x41);
    write32(&mut block, 0x1104, 0x81);
    write32(&mut block, 0x1108, 0);
    write32(&mut block, 0x110c, 0);
    assert_eq!(read32(&mut block, 0x1100), 0x40);
    assert_eq!(read32(&mut block, 0x1104), 0x80);
    assert_eq!(read32(&mut block, 0x1108), 0x2);
    assert_eq!(read32(&mut block, 0x110c), 0x4);
    assert!(block.locked(1));
    // The other planes stay writable.
    write32(&mut block, 0x0100, 0x99);
    assert_eq!(read32(&mut block, 0x0100), 0x99);
    // A reset unlocks.
    block.reset().unwrap();
    assert!(!block.locked(1));
    assert_eq!(read32(&mut block, 0x1100), 0);
}

#[test]
fn the_cache_status_reads_its_value_and_the_broadcast_register_is_stored() {
    let mut block = AmccLock::new(LAYOUT);
    for plane in 0..3u64 {
        assert_eq!(read32(&mut block, plane * 0x1000 + 0x200), 0x5);
        write32(&mut block, plane * 0x1000 + 0x200, 0xf);
        assert_eq!(read32(&mut block, plane * 0x1000 + 0x200), 0x5);
    }
    assert_eq!(read32(&mut block, 0x3008), 0);
    write32(&mut block, 0x3008, 0x2);
    assert_eq!(read32(&mut block, 0x3008), 0x2);
}

#[test]
fn an_offset_with_no_register_reads_zero_and_drops_a_write() {
    let mut block = AmccLock::new(LAYOUT);
    for offset in [0x0, 0x110 - 0x100, 0x1300, 0x3000, 0x3004] {
        write32(&mut block, offset, 0xffff_ffff);
        assert_eq!(read32(&mut block, offset), 0, "{offset:#x}");
    }
}

#[test]
fn a_snapshot_keeps_the_registers_and_the_lock() {
    let mut block = AmccLock::new(LAYOUT);
    write32(&mut block, 0x2100, 0x12);
    write32(&mut block, 0x210c, 0x4);
    write32(&mut block, 0x3008, 0x2);
    let saved = block.save_state().unwrap();
    assert_eq!(block.state_id(), "apple/amcc@300000000");
    let mut restored = AmccLock::new(LAYOUT);
    restored.restore_state(&saved).unwrap();
    assert_eq!(read32(&mut restored, 0x2100), 0x12);
    assert!(restored.locked(2));
    write32(&mut restored, 0x2100, 0x13);
    assert_eq!(read32(&mut restored, 0x2100), 0x12);
    assert_eq!(read32(&mut restored, 0x3008), 0x2);
    // A section of another layout is refused.
    let mut other = AmccLock::new(Layout {
        plane_count: 2,
        ..LAYOUT
    });
    assert!(other.restore_state(&saved).is_err());
}
