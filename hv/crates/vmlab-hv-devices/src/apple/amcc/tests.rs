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
    cache_counts: CacheCounts {
        offset: 0x204,
        data_shift: 12,
        tag_shift: 4,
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
    plane_words: PlaneWords {
        offset: 0x800,
        words: &[0x1111_0001, 0, 0x3333_0003],
    },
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
    }
    assert_eq!(read32(&mut block, 0x3008), 0);
    write32(&mut block, 0x3008, 0x2);
    assert_eq!(read32(&mut block, 0x3008), 0x2);
}

/// Card #2739: the enable keeps the ways written under its mask, in each
/// plane by itself, and the counts follow it in both fields at once.
#[test]
fn the_cache_counts_follow_the_ways_written_to_the_enable() {
    let mut block = AmccLock::new(LAYOUT);
    // At reset the counts are those of the layout's value.
    assert_eq!(read32(&mut block, 0x204), 0x5 << 12 | 0x5 << 4);
    write32(&mut block, 0x1200, 0xffff_fff9);
    assert_eq!(read32(&mut block, 0x1200), 0x9);
    assert_eq!(read32(&mut block, 0x1204), 0x9 << 12 | 0x9 << 4);
    // The other planes keep theirs.
    assert_eq!(read32(&mut block, 0x200), 0x5);
    assert_eq!(read32(&mut block, 0x2204), 0x5 << 12 | 0x5 << 4);
    // A write of the counts is dropped.
    write32(&mut block, 0x1204, 0);
    assert_eq!(read32(&mut block, 0x1204), 0x9 << 12 | 0x9 << 4);
    // Ways of 0 turn the cache off again.
    write32(&mut block, 0x1200, 0);
    assert_eq!(read32(&mut block, 0x1204), 0);
    // An access of 8 bytes is the enable and the counts, low first.
    write32(&mut block, 0x200, 0x3);
    let mut both = [0u8; 8];
    block.read(0x200, &mut both);
    assert_eq!(u64::from_le_bytes(both), (0x3 << 12 | 0x3 << 4) << 32 | 0x3);
    // A snapshot keeps the enable, one from before the card restores the
    // layout's value, and a reset gives it back.
    write32(&mut block, 0x2200, 0x7);
    let saved = block.save_state().unwrap();
    let mut restored = AmccLock::new(LAYOUT);
    restored.restore_state(&saved).unwrap();
    assert_eq!(read32(&mut restored, 0x2204), 0x7 << 12 | 0x7 << 4);
    let mut old: serde_json::Value = serde_json::from_slice(&saved).unwrap();
    old.as_object_mut().unwrap().remove("cache").unwrap();
    restored
        .restore_state(&serde_json::to_vec(&old).unwrap())
        .unwrap();
    assert_eq!(read32(&mut restored, 0x2200), 0x5);
    block.reset().unwrap();
    assert_eq!(read32(&mut block, 0x2204), 0x5 << 12 | 0x5 << 4);
}

/// Card #2739: while the broadcast register holds its value, a write of
/// plane 0 goes to every plane, and a write of another plane to that one.
#[test]
fn under_the_broadcast_a_write_of_plane_zero_goes_to_every_plane() {
    let mut block = AmccLock::new(LAYOUT);
    // Not yet: the bit of the value is not set (0x1 is outside it).
    write32(&mut block, 0x3008, 0x1);
    write32(&mut block, 0x200, 0x9);
    assert_eq!(read32(&mut block, 0x1200), 0x5);
    write32(&mut block, 0x3008, 0x2);
    // The cache enable, a plane word and a CTRR register.
    write32(&mut block, 0x200, 0x3);
    write32(&mut block, 0x804, 0x7777_0007);
    write32(&mut block, 0x100, 0x44);
    for plane in 0..3u64 {
        let base = plane * 0x1000;
        assert_eq!(read32(&mut block, base + 0x200), 0x3, "plane {plane}");
        assert_eq!(read32(&mut block, base + 0x204), 0x3 << 12 | 0x3 << 4);
        assert_eq!(read32(&mut block, base + 0x804), 0x7777_0007);
        assert_eq!(read32(&mut block, base + 0x100), 0x44);
    }
    // A write of plane 1 under the broadcast stays in plane 1.
    write32(&mut block, 0x1804, 0x1);
    assert_eq!(read32(&mut block, 0x804), 0x7777_0007);
    assert_eq!(read32(&mut block, 0x1804), 0x1);
    assert_eq!(read32(&mut block, 0x2804), 0x7777_0007);
    // A locked plane keeps its CTRR registers under the broadcast too.
    write32(&mut block, 0x110c, 0x4);
    write32(&mut block, 0x100, 0x55);
    assert_eq!(read32(&mut block, 0x100), 0x55);
    assert_eq!(read32(&mut block, 0x1100), 0x44);
    assert_eq!(read32(&mut block, 0x2100), 0x55);
    // With the bit clear again a write is of one plane.
    write32(&mut block, 0x3008, 0);
    write32(&mut block, 0x200, 0x1);
    assert_eq!(read32(&mut block, 0x200), 0x1);
    assert_eq!(read32(&mut block, 0x1200), 0x3);
}

/// The enable of the M1 as the 13.5 kext uses it (the trace of MC6q): 16
/// ways written to plane 0, and the counts of m1n1's `mcc_enable_cache`.
#[test]
fn the_m1_reads_sixteen_data_and_tag_ways_after_the_enable() {
    let mut block = AmccLock::new(M1);
    for plane in 0..4u64 {
        let base = plane * 0x4_0000;
        assert_eq!(read32(&mut block, base + 0x1c00), 0);
        assert_eq!(read32(&mut block, base + 0x1c04), 0);
    }
    // The kext's order: the broadcast bit, the enable of plane 0, the bit
    // clear, then the counts of each plane.
    write32(&mut block, 0x10_000c, 1);
    write32(&mut block, 0x1c00, 16);
    write32(&mut block, 0x10_000c, 0);
    for plane in 0..4u64 {
        let base = plane * 0x4_0000;
        assert_eq!(read32(&mut block, base + 0x1c00), 16);
        // T2: (status & (0x7c00 | 0x3e0)) == (16 << 10 | 16 << 5).
        assert_eq!(read32(&mut block, base + 0x1c04) & 0x7fe0, 0x4200);
    }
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

#[test]
fn the_plane_words_read_their_values_in_each_plane_and_keep_a_write() {
    let mut block = AmccLock::new(LAYOUT);
    for plane in 0..3u64 {
        let base = plane * 0x1000;
        for (index, value) in [0x1111_0001, 0, 0x3333_0003].into_iter().enumerate() {
            let offset = base + 0x800 + 4 * index as u64;
            assert_eq!(read32(&mut block, offset), value, "{offset:#x}");
        }
        // The words before and after the range have no register.
        write32(&mut block, base + 0x7fc, 0xffff_ffff);
        write32(&mut block, base + 0x80c, 0xffff_ffff);
        assert_eq!(read32(&mut block, base + 0x7fc), 0);
        assert_eq!(read32(&mut block, base + 0x80c), 0);
    }
    // No plane past the last one has them.
    assert_eq!(read32(&mut block, 0x3800), 0);
    // An access of 8 bytes is two words, and a byte read is a part of one.
    let mut data = [0; 8];
    block.read(0x1800, &mut data);
    assert_eq!(u64::from_le_bytes(data), 0x1111_0001);
    let mut data = [0; 1];
    block.read(0x280b, &mut data);
    assert_eq!(data, [0x33]);
    // A word keeps what is written, in its plane only.
    write32(&mut block, 0x1804, 0x2222_0002);
    assert_eq!(read32(&mut block, 0x1804), 0x2222_0002);
    assert_eq!(read32(&mut block, 0x0804), 0);
    assert_eq!(read32(&mut block, 0x2804), 0);
    // A byte write merges into the word.
    block.write(0x0801, &[0xab]);
    assert_eq!(read32(&mut block, 0x0800), 0x1111_ab01);
    // The lock of the plane's CTRR registers does not hold these words.
    write32(&mut block, 0x110c, 0x4);
    assert!(block.locked(1));
    write32(&mut block, 0x1808, 0x4444_0004);
    assert_eq!(read32(&mut block, 0x1808), 0x4444_0004);
    // A snapshot keeps the written words.
    let saved = block.save_state().unwrap();
    let mut restored = AmccLock::new(LAYOUT);
    restored.restore_state(&saved).unwrap();
    assert_eq!(read32(&mut restored, 0x0800), 0x1111_ab01);
    assert_eq!(read32(&mut restored, 0x1804), 0x2222_0002);
    assert_eq!(read32(&mut restored, 0x1808), 0x4444_0004);
    assert_eq!(read32(&mut restored, 0x2808), 0x3333_0003);
    // A reset puts the values of the layout back.
    block.reset().unwrap();
    assert_eq!(read32(&mut block, 0x0800), 0x1111_0001);
    assert_eq!(read32(&mut block, 0x1804), 0);
    assert_eq!(read32(&mut block, 0x1808), 0x3333_0003);
}

/// A snapshot from before card #2730 has no words of the planes: it
/// restores the layout's values. One whose words do not fit is refused.
#[test]
fn a_snapshot_without_the_plane_words_restores_the_layouts_values() {
    let plane = r#"{"lower":18,"upper":0,"enable":0,"lock":0}"#;
    let old = format!(r#"{{"planes":[{plane},{plane},{plane}],"broadcast":2}}"#);
    let mut block = AmccLock::new(LAYOUT);
    write32(&mut block, 0x0800, 0x5555_0005);
    block.restore_state(old.as_bytes()).unwrap();
    assert_eq!(read32(&mut block, 0x2100), 18);
    assert_eq!(read32(&mut block, 0x3008), 2);
    assert_eq!(read32(&mut block, 0x0800), 0x1111_0001);
    assert_eq!(read32(&mut block, 0x2808), 0x3333_0003);
    let short = format!(
        r#"{{"planes":[{plane},{plane},{plane}],"broadcast":0,"plane_words":[[1,2,3],[1,2,3],[1,2]]}}"#
    );
    assert!(block.restore_state(short.as_bytes()).is_err());
    let few = format!(
        r#"{{"planes":[{plane},{plane},{plane}],"broadcast":0,"plane_words":[[1,2,3],[1,2,3]]}}"#
    );
    assert!(block.restore_state(few.as_bytes()).is_err());
}

/// The reading of card #2730 (the J293 Mac, m1n1's screen page): each of
/// the four planes of the M1 answers the 64 words from +0xa000 to +0xa0fc,
/// the word of the DSID limits assertion (+0xa010, MC6k) is not 0, and the
/// CTRR rules of card #2684 hold beside them.
#[test]
fn each_plane_of_the_m1_answers_the_read_words_and_keeps_the_ctrr_rules() {
    assert_eq!(M1_PLANE_WORDS.offset, 0xa000);
    assert_eq!(M1_PLANE_WORDS.words.len(), 64);
    // The range ends at +0xa0fc, inside a plane.
    assert!(0xa0fc < u64::from(M1.plane_stride));
    let mut block = AmccLock::new(M1);
    for plane in 0..4u64 {
        let base = plane * 0x4_0000;
        for (index, value) in M1_PLANE_WORDS.words.iter().enumerate() {
            let offset = base + 0xa000 + 4 * index as u64;
            assert_eq!(read32(&mut block, offset), *value, "{offset:#x}");
        }
        assert_eq!(read32(&mut block, base + 0xa010), 0x0002_0040);
        // The rows of the reading: its first and its last word that is
        // not 0, and the half that is 0.
        assert_eq!(read32(&mut block, base + 0xa000), 0x0001_0040);
        assert_eq!(read32(&mut block, base + 0xa07c), 0x0040_0040);
        for offset in (0xa080..=0xa0fc).step_by(4) {
            assert_eq!(read32(&mut block, base + offset), 0, "{offset:#x}");
        }
        // Nothing is filled outside the read range.
        assert_eq!(read32(&mut block, base + 0x9ffc), 0);
        assert_eq!(read32(&mut block, base + 0xa100), 0);
        // A word keeps a write, as the kext's writes of plane 0 need.
        write32(&mut block, base + 0xa038, 0x0040_0020);
        assert_eq!(read32(&mut block, base + 0xa038), 0x0040_0020);
        // The CTRR limits read 0 at reset (Q5), keep a write, and the
        // lock makes them read-only.
        assert_eq!(read32(&mut block, base + 0x680), 0);
        assert_eq!(read32(&mut block, base + 0x684), 0);
        write32(&mut block, base + 0x680, 0x40);
        write32(&mut block, base + 0x684, 0x80);
        write32(&mut block, base + 0x688, 0x1);
        write32(&mut block, base + 0x68c, 0x1);
        assert!(block.locked(plane as usize));
        write32(&mut block, base + 0x680, 0x41);
        assert_eq!(read32(&mut block, base + 0x680), 0x40);
        assert_eq!(read32(&mut block, base + 0x684), 0x80);
        assert_eq!(read32(&mut block, base + 0xa010), 0x0002_0040);
    }
    block.reset().unwrap();
    assert_eq!(read32(&mut block, 0x680), 0);
    assert_eq!(read32(&mut block, 0xa010), 0x0002_0040);
    assert_eq!(read32(&mut block, 0xa038), 0x0001_0020);
}

/// Made-up DCS blocks: three blocks 0x1000 apart, two registers at offsets
/// and with values of our own.
const DCS: DcsLayout = DcsLayout {
    phys_addr: 0x3_0010_0000,
    block_count: 3,
    block_stride: 0x1000,
    dramcfg0: Field {
        offset: 0x1c4,
        mask: 0xffff_ffff,
        value: 0x1122_3344,
    },
    dramcfg1: Field {
        offset: 0x1bc,
        mask: 0xffff_ffff,
        value: 0x5566_7788,
    },
};

fn word(register: &mut DramCfg) -> u32 {
    let mut data = [0; 4];
    register.read(0, &mut data);
    u32::from_le_bytes(data)
}

#[test]
fn each_dcs_block_has_its_two_registers_at_their_addresses() {
    let registers = DCS.registers();
    let addresses: Vec<u64> = registers.iter().map(|(address, _)| *address).collect();
    assert_eq!(
        addresses,
        [
            0x3_0010_01c4,
            0x3_0010_01bc,
            0x3_0010_11c4,
            0x3_0010_11bc,
            0x3_0010_21c4,
            0x3_0010_21bc,
        ]
    );
    for (index, (_, mut register)) in registers.into_iter().enumerate() {
        let value = if index % 2 == 0 {
            0x1122_3344
        } else {
            0x5566_7788
        };
        assert_eq!(word(&mut register), value);
    }
}

#[test]
fn a_dcs_register_drops_a_write_and_reads_zero_past_its_word() {
    let (_, mut register) = DCS.registers().remove(0);
    register.write(0, &0xffff_ffffu32.to_le_bytes());
    register.write(1, &[0]);
    assert_eq!(word(&mut register), 0x1122_3344);
    // Parts of the word, by byte.
    let mut data = [0xaa; 2];
    register.read(1, &mut data);
    assert_eq!(data, [0x33, 0x22]);
    // An access that runs past the word: zeros there.
    let mut data = [0xaa; 8];
    register.read(0, &mut data);
    assert_eq!(u64::from_le_bytes(data), 0x1122_3344);
    let mut data = [0xaa; 4];
    register.read(2, &mut data);
    assert_eq!(data, [0x22, 0x11, 0, 0]);
}

/// The 16 reads of the 13.5 kext (MC6k F6): `DRAMCFG0`, then `DRAMCFG1`,
/// of each of the 8 blocks of the T8103, with the default values of m1n1
/// v1.9.9 (T2, `src/mcc.c`).
#[test]
fn the_sixteen_reads_of_the_m1_give_the_default_values_of_m1n1() {
    let mut registers = M1_DCS.registers();
    assert_eq!(registers.len(), 16);
    for block in 0..8u64 {
        let base = 0x2_0020_0000 + block * 0x4_0000;
        let (address, register) = &mut registers[2 * block as usize];
        assert_eq!(*address, base + 0xdc4);
        assert_eq!(word(register), 0x0813_057f);
        let (address, register) = &mut registers[2 * block as usize + 1];
        assert_eq!(*address, base + 0xdbc);
        assert_eq!(word(register), 0x0180_0180);
    }
    // The blocks are past the lock block's aperture, and end below the
    // next device range.
    assert!(M1_DCS.phys_addr >= M1.aperture_phys_addr + u64::from(M1.aperture_size));
    // A write changes nothing, as with no device there.
    for (_, register) in &mut registers {
        register.write(0, &0x133u32.to_le_bytes());
    }
    assert_eq!(word(&mut registers[0].1), 0x0813_057f);
    assert_eq!(word(&mut registers[1].1), 0x0180_0180);
}

/// G1453 (card #3258): the limits that the boot stage sets are there at
/// each reset, in pages from the start of RAM, on every plane, and the
/// guest still writes them until it locks.
#[test]
fn the_boot_stage_sets_the_limits_of_the_read_only_region() {
    let ram = 0x8_0000_0000;
    let layout = LAYOUT.with_region(ram, ram + 0x20_0000, ram + 0x34_5000);
    let mut block = AmccLock::new(layout);
    for round in 0..2 {
        for plane in 0..3u64 {
            let base = plane * 0x1000;
            assert_eq!(read32(&mut block, base + 0x100), 0x200, "{round}");
            // The last page of the region, not the one after it.
            assert_eq!(read32(&mut block, base + 0x104), 0x344, "{round}");
            assert_eq!(read32(&mut block, base + 0x108), 0);
            assert!(!block.locked(plane as usize));
            write32(&mut block, base + 0x100, 0x7);
            assert_eq!(read32(&mut block, base + 0x100), 0x7);
        }
        block.reset().unwrap();
    }
    // Without a region the limits are 0, as 13.5 finds them.
    assert_eq!(read32(&mut AmccLock::new(LAYOUT), 0x104), 0);
}
