//! The empty NVRAM store that the boot stage hands the kernel in the tree
//! (phase macos-m1, V3g, card MC6b): the image of one bank with no
//! variable, which `macos_tree::FILLS` writes as `/chosen`
//! `nvram-proxy-data`, beside its size (`nvram-bank-size`), the number of
//! banks (`nvram-bank-count`) and the bank in use (`nvram-current-bank`).
//!
//! Why (MC6-REPORT.md, MC6b): the 13.5 kernel reads the four properties
//! when IOKit starts. With a bank size of 0 it makes its handler of the
//! store without an image and then reads the first byte of that absent
//! image: a data abort at address 0. A loader gives the kernel a bank of
//! the size that it names, so the fills do.
//!
//! The form is the one that the kernel's reader checks, which T3 gives
//! (`xnu-8796.141.3`, `iokit/Kernel/IONVRAMCHRPHandler.cpp`, read for
//! facts, nothing copied): 16-byte partition headers (a signature, a
//! checksum of the header, the length in 16-byte blocks, a name of 12
//! bytes), the first one the store's own, named `nvram` and followed by an
//! Adler-32 of the rest of the bank, a generation and 8 bytes of padding;
//! then the partitions `common` and `system`, whose data is variables as
//! `name=value` separated by a zero byte, and ends at the first empty
//! name. An empty partition is zeros.
//!
//! Ours, not a reading of a real machine (mark TR): the size of the bank
//! and of each partition, one bank, and the signature bytes, which the
//! kernel's reader does not check (*from memory*: the CHRP values). The
//! store is made new at each boot: keeping it with the machine's state,
//! and the flash chip behind it, are H7 and MU10 (MC8).

/// The size of the bank in bytes.
pub const BANK_SIZE: u32 = 0x1_0000;
/// The number of banks of the store.
pub const BANK_COUNT: u32 = 1;
/// The bank in use.
pub const CURRENT_BANK: u32 = 0;

/// The unit of a partition's length.
const BLOCK: usize = 16;
/// The store's own header: a partition header, the Adler-32, the
/// generation and the padding.
const STORE_HEADER: usize = 32;
/// The offset of the Adler-32 and of the first byte that it covers.
const ADLER_AT: usize = 16;
const ADLER_FROM: usize = 20;
/// The whole `system` partition, its header included.
const SYSTEM_SIZE: usize = 0x4000;
/// The generation of a store that was never written again.
const GENERATION: u32 = 1;

/// The signature bytes (*from memory*, not checked by the kernel's
/// reader).
const SIGNATURE_STORE: u8 = 0x5a;
const SIGNATURE_PARTITION: u8 = 0x70;

/// A partition header for a partition of `size` bytes, its header
/// included.
fn header(signature: u8, name: &str, size: usize) -> [u8; BLOCK] {
    let mut header = [0u8; BLOCK];
    header[0] = signature;
    let blocks = u16::try_from(size / BLOCK).expect("a partition below 1 MiB");
    header[2..4].copy_from_slice(&blocks.to_le_bytes());
    header[4..4 + name.len()].copy_from_slice(name.as_bytes());
    header[1] = header_checksum(&header);
    header
}

/// The checksum of a partition header: the signature and the bytes after
/// the checksum, summed with the carry folded into 8 bits.
pub(crate) fn header_checksum(header: &[u8; BLOCK]) -> u8 {
    let mut sum = u32::from(header[0]) + header[2..].iter().map(|b| u32::from(*b)).sum::<u32>();
    while sum > 0xff {
        sum = (sum & 0xff) + (sum >> 8);
    }
    sum as u8
}

/// Adler-32 of `bytes`.
pub(crate) fn adler32(bytes: &[u8]) -> u32 {
    let (mut low, mut high) = (1u32, 0u32);
    for byte in bytes {
        low = (low + u32::from(*byte)) % 65521;
        high = (high + low) % 65521;
    }
    (high << 16) | low
}

/// The image of the bank with no variable: [`BANK_SIZE`] bytes.
pub fn empty_bank() -> Vec<u8> {
    let size = BANK_SIZE as usize;
    let common = size - STORE_HEADER - SYSTEM_SIZE;
    let mut bank = vec![0u8; size];
    bank[..BLOCK].copy_from_slice(&header(SIGNATURE_STORE, "nvram", STORE_HEADER));
    bank[ADLER_FROM..ADLER_FROM + 4].copy_from_slice(&GENERATION.to_le_bytes());
    bank[STORE_HEADER..STORE_HEADER + BLOCK].copy_from_slice(&header(
        SIGNATURE_PARTITION,
        "common",
        common,
    ));
    let system = STORE_HEADER + common;
    bank[system..system + BLOCK].copy_from_slice(&header(
        SIGNATURE_PARTITION,
        "system",
        SYSTEM_SIZE,
    ));
    let adler = adler32(&bank[ADLER_FROM..]);
    bank[ADLER_AT..ADLER_AT + 4].copy_from_slice(&adler.to_le_bytes());
    bank
}

#[cfg(test)]
mod tests;
