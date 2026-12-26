//! SART against `sart.c` (P3 of phase asahi, card Z11): the words of an
//! entry as Linux and U-Boot write them, the ranges they allow, an entry
//! removed, a snapshot and a reset.

use super::*;

/// What `sart2_set_entry` writes for a range: the address first, then the
/// configuration with the flags 0xff.
fn add(sart: &mut Sart, n: usize, address: u64, size: u64) {
    let mut bus = |offset: u64, value: u32| sart.write(offset, &value.to_le_bytes());
    bus(PADDR + 4 * n as u64, (address >> PAGE_SHIFT) as u32);
    bus(
        CONFIG + 4 * n as u64,
        0xff << 24 | (size >> PAGE_SHIFT) as u32,
    );
}

fn read(sart: &mut Sart, offset: u64) -> u32 {
    let mut data = [0; 4];
    sart.read(offset, &mut data);
    u32::from_le_bytes(data)
}

#[test]
fn an_entry_reads_back_as_the_driver_wrote_it_and_allows_its_range_only() {
    let mut sart = Sart::new("sart");
    assert!(!sart.allows(0x8_1000_0000, 0x80), "empty at power-on");
    for n in 0..ENTRIES {
        assert_eq!(
            read(&mut sart, CONFIG + 4 * n as u64),
            0,
            "no boot loader entry"
        );
    }
    add(&mut sart, 3, 0x8_1000_0000, 0x4000);
    assert_eq!(read(&mut sart, PADDR + 12), 0x81_0000);
    assert_eq!(read(&mut sart, CONFIG + 12), 0xff00_0004);
    assert_eq!(sart.entry(3), (0xff, 0x8_1000_0000, 0x4000));
    assert!(sart.allows(0x8_1000_0000, 0x4000));
    assert!(sart.allows(0x8_1000_3f80, 0x80));
    assert!(!sart.allows(0x8_1000_3f80, 0x81), "past the end");
    assert!(!sart.allows(0x8_0fff_ff80, 0x100), "before the start");
    assert!(!sart.allows(u64::MAX, 2), "no wrap");
    // apple_sart_remove_allowed_region: flags, address and size 0.
    sart.write(PADDR + 12, &0u32.to_le_bytes());
    sart.write(CONFIG + 12, &0u32.to_le_bytes());
    assert!(!sart.allows(0x8_1000_0000, 0x80));
}

#[test]
fn an_entry_without_flags_allows_nothing() {
    let mut sart = Sart::new("sart");
    sart.write(PADDR, &0x81_0000u32.to_le_bytes());
    sart.write(CONFIG, &4u32.to_le_bytes());
    assert!(!sart.allows(0x8_1000_0000, 0x10));
}

#[test]
fn a_snapshot_keeps_the_entries_and_a_reset_empties_them() {
    let mut sart = Sart::new("sart");
    add(&mut sart, 0, 0x8_2000_0000, 0x1000);
    add(&mut sart, 15, 0x8_3000_0000, 0x2000);
    let saved = sart.save_state().unwrap();
    let mut other = Sart::new("sart");
    other.restore_state(&saved).unwrap();
    assert!(other.allows(0x8_3000_1000, 0x1000));
    assert_eq!(other.entry(0), sart.entry(0));
    assert!(
        other
            .restore_state(b"{\"config\":[],\"paddr\":[]}")
            .is_err()
    );
    other.reset().unwrap();
    assert!(!other.allows(0x8_2000_0000, 1));
    assert_eq!(read(&mut other, CONFIG + 60), 0);
}

/// Card #3260, stop G1500: the kernel of 27.3.1 reads three words, the
/// offsets of a trace of our model. The value is ours.
#[test]
fn the_throttle_words_limit_nothing_and_are_there_under_the_monitors_only() {
    let mut plain = Sart::new("sart");
    let mut sart = Sart::new("sart").under_monitors(true);
    for offset in [0x8014, 0x801c, 0x8024] {
        assert_eq!(read(&mut sart, offset), u32::MAX, "{offset:#x}");
        assert_eq!(read(&mut plain, offset), 0, "{offset:#x} without monitors");
    }
    for offset in [0x8010, 0x8018, 0x8020, 0x802c] {
        assert_eq!(read(&mut sart, offset), 0, "{offset:#x}");
    }
    sart.reset().unwrap();
    assert_eq!(read(&mut sart, 0x8014), u32::MAX, "after a reset");
    assert!(!sart.allows(0x8_1000_0000, 0x10), "no entry of the list");
}
