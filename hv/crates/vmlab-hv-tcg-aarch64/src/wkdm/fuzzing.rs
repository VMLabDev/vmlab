//! The body of the fuzz target `apple_wkdm` (card #3485): the data that a
//! guest hands to `wkdmd`. `fuzz/fuzz_targets/apple_wkdm.rs` compiles the
//! module by its path, and the tests run [`one`] for a fixed number of
//! iterations.
//!
//! The first byte of an input chooses what the rest is, modulo three: the
//! compressed data itself, a page, or patches to the data of a made-up page.
//! A patch is a two-byte offset and a byte.

use super::{PAGE, Packed, compress, expand, length};

/// A page of our own with every tag in it.
pub fn page() -> [u8; PAGE] {
    let mut page = [0; PAGE];
    for (index, word) in page.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let index = index as u32;
        let value = match index % 7 {
            0 | 3 => 0,
            1 => 0x1234_5400 + index % 512,
            2 | 4 => 0xcafe_0000 | (index / 64) << 10,
            _ => index.wrapping_mul(0x9e37_79b1),
        };
        // Some whole runs, so that the page gets smaller.
        *word = if index % 512 > 384 { 7 } else { value }.to_le_bytes();
    }
    page
}

/// One input. It must not panic. What expands does so with the length that
/// its header gives, and a page that compresses comes back.
pub fn one(input: &[u8]) {
    let Some((kind, rest)) = input.split_first() else {
        return;
    };
    let mut bytes = [0; PAGE];
    let mut out = [0; PAGE];
    if kind % 3 == 2 {
        assert!(matches!(compress(&page(), &mut bytes), Packed::Data(_)));
        for patch in rest.as_chunks::<3>().0 {
            let at = u16::from_le_bytes([patch[0], patch[1]]);
            bytes[usize::from(at) % PAGE] = patch[2];
        }
    } else {
        let count = rest.len().min(PAGE);
        bytes[..count].copy_from_slice(&rest[..count]);
    }
    if kind % 3 == 1 {
        if let Packed::Data(packed) = compress(&bytes, &mut out) {
            // What lies after the data is not read.
            out[packed..].fill(0xa5);
            let mut back = [0x5a; PAGE];
            let read = expand(&out, &mut back).expect("our own data");
            assert_eq!(read.next_multiple_of(64), packed);
            assert_eq!(back, bytes);
        }
    } else if let Some(read) = expand(&bytes, &mut out) {
        assert_eq!(length(&bytes), Some(read));
        assert!(read < PAGE);
    }
}
