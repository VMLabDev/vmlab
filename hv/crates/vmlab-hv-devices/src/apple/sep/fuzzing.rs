//! The body of the fuzz target `apple_sep` (card #3044): a request of the
//! SEP's key store (`key_store.rs`) from a guest's buffers.
//! `fuzz/fuzz_targets/apple_sep.rs` compiles the two files by their paths
//! and calls [`one`]. The tests of `sep.rs` run it over a seeded mutator
//! too, so the merge bar fuzzes the reader.

use std::sync::{Arc, Mutex};

use super::key_bags::{
    CHECK, KeyBags, LOAD, MAKE, SAVE, SESSION_STATE, SET_SESSION, UNLOCK, version,
};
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

/// The password of the fuzzed key bags.
const SECRET: &[u8] = b"made up";

/// A request with `body`, filled up to whole words as a guest does, behind a
/// head that says `version`.
pub fn request(version: u32, body: &[u8]) -> key_store::Request {
    let mut bytes = vec![0; key_store::VERSION];
    bytes.extend(version.to_le_bytes());
    bytes.extend(body);
    let size = bytes.len().max(key_store::REQUEST_HEAD + 8);
    bytes.resize(size.next_multiple_of(4), 0);
    let checksum = key_store::digest16(&bytes[0x14..]);
    bytes[0x04..0x14].copy_from_slice(&checksum);
    key_store::Request::parse(0, bytes).expect("a head and more")
}

/// Run `data` as a sequence of requests of the key bags (card #3678): for
/// each a command, a version, the size of its body and the body. None may
/// panic, and none may unlock the bag that stands there with [`SECRET`].
pub fn key_bags(mut data: &[u8]) {
    let mut bags = KeyBags::in_memory();
    let secret = [&(SECRET.len() as u32).to_le_bytes(), SECRET, &[0]].concat();
    let make = [&[0; 16], &secret[..], &[0; 8]].concat();
    let made = bags.run(MAKE, &request(4, &make)).unwrap().unwrap();
    assert_eq!(made[..4], 1i32.to_le_bytes());
    let locked = |bags: &mut KeyBags| match bags.is_unlocked(1) {
        Some(unlocked) => !unlocked,
        // The guest took the handle away.
        None => true,
    };
    let known = data.windows(SECRET.len()).any(|bytes| bytes == SECRET);
    const COMMANDS: [u8; 7] = [LOAD, SAVE, SESSION_STATE, SET_SESSION, UNLOCK, CHECK, MAKE];
    for _ in 0..32 {
        let Some(([command, other, size], rest)) = data.split_first_chunk::<3>() else {
            break;
        };
        let (body, rest) = rest.split_at(rest.len().min(usize::from(*size)));
        data = rest;
        let command = COMMANDS
            .get(usize::from(*command))
            .copied()
            .unwrap_or(*command);
        // Mostly the version of the command.
        let version = match (*other, version(command)) {
            (0..0xf0, Some(version)) => version,
            _ => u32::from(*other % 8),
        };
        let _ = bags.run(command, &request(version, body));
        assert!(known || locked(&mut bags));
    }
}
