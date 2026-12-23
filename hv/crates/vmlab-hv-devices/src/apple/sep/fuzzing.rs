//! The body of the fuzz target `apple_sep` (card #3044): a request of the
//! SEP's key store (`key_store.rs`) from a guest's buffers.
//! `fuzz/fuzz_targets/apple_sep.rs` compiles the two files by their paths
//! and calls [`one`]. The tests of `sep.rs` run it over a seeded mutator
//! too, so the merge bar fuzzes the reader.

use std::sync::{Arc, Mutex};

use super::key_store::{self, Bad, Buffer, PAGE, PARTS};

/// The bytes of an input before the request: the command, the size of the
/// message, and the input buffer's length.
pub const HEAD: usize = 5;

/// Run one input. It must neither panic nor hang, no access may be outside
/// the buffer that the guest set up, and a request that was read has the
/// size of its message and its parts inside. `true`: it was read.
pub fn one(data: &[u8]) -> bool {
    let Some((head, memory)) = data.split_first_chunk::<HEAD>() else {
        return false;
    };
    let command = head[0];
    let size = u16::from_le_bytes([head[1], head[2]]);
    let len = u32::from(u16::from_le_bytes([head[3], head[4]]));
    let base = 3 * PAGE;
    let buffer = Buffer {
        page: Some(3),
        len: Some(len),
    };
    let seen = Arc::new(Mutex::new(0));
    let guest: key_store::Read = {
        let (seen, memory) = (seen.clone(), memory.to_vec());
        Arc::new(move |at, bytes: &mut [u8]| {
            assert!(at >= base && at - base + bytes.len() as u64 <= u64::from(len));
            *seen.lock().unwrap() += 1;
            let from = (at - base) as usize;
            let Some(source) = memory.get(from..from + bytes.len()) else {
                return false;
            };
            bytes.copy_from_slice(source);
            true
        })
    };
    let request = key_store::read(buffer, command, size, &guest);
    assert_eq!(*seen.lock().unwrap() == 0, request == Err(Bad::PastBuffer));
    let Ok(request) = request else {
        return false;
    };
    assert_eq!(request.head()[..], memory[..key_store::REQUEST_HEAD]);
    for (_, offset) in PARTS.iter().filter(|part| part.0 == command) {
        let part = request.part(*offset).expect("a checked part");
        assert!(offset + 4 + part.len() <= usize::from(size));
    }
    true
}
