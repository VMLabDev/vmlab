//! The empty bank, read as the kernel's reader reads a bank (T3,
//! `IONVRAMCHRPHandler.cpp`): the store's header by its name and its
//! checksum, the Adler-32, then the walk over the partitions.

use super::*;

/// The partitions of `bank` after the store's header: the name, the offset
/// of the data and its size, as the walk of the reader finds them.
fn partitions(bank: &[u8]) -> Vec<(String, usize, usize)> {
    let mut found = Vec::new();
    let mut at = 0;
    while at < bank.len() {
        let header: [u8; 16] = bank[at..at + 16].try_into().unwrap();
        let length = usize::from(u16::from_le_bytes([header[2], header[3]])) * 16;
        if length < 16 || at + length > bank.len() {
            break;
        }
        let name: Vec<u8> = header[4..]
            .iter()
            .copied()
            .take_while(|b| *b != 0)
            .collect();
        found.push((String::from_utf8(name).unwrap(), at + 16, length - 16));
        at += length;
    }
    assert_eq!(at, bank.len(), "the partitions cover the bank");
    found
}

#[test]
fn the_empty_bank_is_a_store_that_the_kernels_reader_accepts() {
    let bank = empty_bank();
    assert_eq!(bank.len(), BANK_SIZE as usize);
    // The store's header: the name and the checksum of the header.
    assert_eq!(&bank[4..9], b"nvram");
    assert_eq!(bank[9], 0);
    let header: [u8; 16] = bank[..16].try_into().unwrap();
    assert_eq!(bank[1], header_checksum(&header));
    // The checksum by hand: 0x5a + 0x02 + "nvram" (0x224) is 0x280, and
    // its carry folded in is 0x82.
    assert_eq!(bank[1], 0x82);
    // The Adler-32 covers the bank from the generation on.
    assert_eq!(
        u32::from_le_bytes(bank[16..20].try_into().unwrap()),
        adler32(&bank[20..])
    );
    assert_eq!(u32::from_le_bytes(bank[20..24].try_into().unwrap()), 1);
    // The walk: the store's header, `common` and `system`, to the end.
    let found = partitions(&bank);
    assert_eq!(
        found,
        [
            ("nvram".to_string(), 16, 16),
            ("common".to_string(), 48, 0x1_0000 - 32 - 0x4000 - 16),
            ("system".to_string(), 0x1_0000 - 0x4000 + 16, 0x4000 - 16),
        ]
    );
    // No variable: the data of each partition is zeros, so the first name
    // is empty.
    for (name, at, size) in &found[1..] {
        assert!(bank[*at..at + size].iter().all(|b| *b == 0), "{name}");
    }
}

#[test]
fn adler32_is_the_public_function() {
    // The value of the public test string of Adler-32.
    assert_eq!(adler32(b"Wikipedia"), 0x11e6_0398);
    assert_eq!(adler32(b""), 1);
}

/// Card #2784: the NVRAM part of the flash is every bank, each the empty
/// one, inside the flash, and `reg` of its node names its offset and its
/// size in 8 bytes.
#[test]
fn the_flash_holds_every_bank_at_the_offset_that_the_tree_names() {
    let image = flash_image();
    assert_eq!(image.len(), (BANK_SIZE * BANK_COUNT) as usize);
    for bank in image.chunks(BANK_SIZE as usize) {
        assert_eq!(bank, empty_bank());
    }
    assert!(FLASH_SIZE.is_power_of_two());
    assert!(FLASH_OFFSET as usize + image.len() <= FLASH_SIZE as usize);
    assert_eq!(1u32 << FLASH_ID[2], FLASH_SIZE);
    let reg = flash_reg();
    assert_eq!(reg[..4], FLASH_OFFSET.to_le_bytes());
    assert_eq!(reg[4..], (image.len() as u32).to_le_bytes());
}
