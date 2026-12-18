//! The AES accelerator (card MC6y, stop Y1). Every key, IV, address and
//! length here is ours or a vector of a public standard: none is a word
//! that a guest wrote.

use std::sync::atomic::{AtomicBool, Ordering};

use parking_lot::Mutex;

use super::cipher::{self, Key, Mode};
use super::*;

fn hex(text: &str) -> Vec<u8> {
    (0..text.len() / 2)
        .map(|at| u8::from_str_radix(&text[2 * at..2 * at + 2], 16).unwrap())
        .collect()
}

fn block(text: &str) -> [u8; 16] {
    hex(text).try_into().unwrap()
}

/// FIPS 197, appendix C: one block under each key length, both ways.
#[test]
fn the_block_cipher_gives_the_vectors_of_fips_197() {
    let plain = block("00112233445566778899aabbccddeeff");
    for (key, cipher) in [
        (
            "000102030405060708090a0b0c0d0e0f",
            "69c4e0d86a7b0430d8cdb78070b4c55a",
        ),
        (
            "000102030405060708090a0b0c0d0e0f1011121314151617",
            "dda97ca4864cdfe06eaf70a0ec0d7191",
        ),
        (
            "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f",
            "8ea2b7ca516745bfeafc49904b496089",
        ),
    ] {
        let key = Key::new(&hex(key)).unwrap();
        let mut data = plain;
        key.encrypt_block(&mut data);
        assert_eq!(data, block(cipher));
        key.decrypt_block(&mut data);
        assert_eq!(data, plain);
    }
    assert!(Key::new(&[0; 20]).is_none());
}

/// NIST SP 800-38A, F.2.1 and F.5.1: two blocks of CBC and of CTR, and
/// the value that each leaves for the next block.
#[test]
fn the_modes_give_the_vectors_of_sp_800_38a() {
    let key = Key::new(&hex("2b7e151628aed2a6abf7158809cf4f3c")).unwrap();
    let plain = hex("6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e51");

    let mut iv = block("000102030405060708090a0b0c0d0e0f");
    let mut data = plain.clone();
    cipher::crypt(&key, Mode::Cbc, true, &mut iv, &mut data);
    assert_eq!(
        data,
        hex("7649abac8119b246cee98e9b12e9197d5086cb9b507219ee95db113a917678b2")
    );
    // The chaining value is the last block of the result.
    assert_eq!(iv, block("5086cb9b507219ee95db113a917678b2"));
    let mut iv = block("000102030405060708090a0b0c0d0e0f");
    cipher::crypt(&key, Mode::Cbc, false, &mut iv, &mut data);
    assert_eq!(data, plain);

    let mut counter = block("f0f1f2f3f4f5f6f7f8f9fafbfcfdfeff");
    let mut data = plain.clone();
    cipher::crypt(&key, Mode::Ctr, true, &mut counter, &mut data);
    assert_eq!(
        data,
        hex("874d6191b620e3261bef6864990db6ce9806f66b7970fdff8617187bb9fffdff")
    );
    // The counter went on by two, with the carry into the next byte.
    assert_eq!(counter, block("f0f1f2f3f4f5f6f7f8f9fafbfcfdff01"));
}

/// A device over a memory of ours, and its interrupt line.
struct Bench {
    aes: Aes,
    memory: Arc<Mutex<Vec<u8>>>,
    line: Arc<Line>,
}

#[derive(Default)]
struct Line(AtomicBool);

impl IrqLine for Line {
    fn set_level(&self, level: bool) {
        self.0.store(level, Ordering::SeqCst);
    }
}

const MEMORY: usize = 0x1000;

fn bench() -> Bench {
    let memory = Arc::new(Mutex::new(vec![0u8; MEMORY]));
    let (reader, writer) = (memory.clone(), memory.clone());
    let read: DmaRead = Arc::new(move |address, bytes: &mut [u8]| {
        let memory = reader.lock();
        let Some(range) = memory.get(address as usize..address as usize + bytes.len()) else {
            return false;
        };
        bytes.copy_from_slice(range);
        true
    });
    let write: DmaWrite = Arc::new(move |address, bytes: &[u8]| {
        let mut memory = writer.lock();
        let Some(range) = memory.get_mut(address as usize..address as usize + bytes.len()) else {
            return false;
        };
        range.copy_from_slice(bytes);
        true
    });
    let mut aes = Aes::new("apple/aes-test", read, write);
    let line = Arc::new(Line::default());
    aes.set_irq(line.clone());
    Bench { aes, memory, line }
}

impl Bench {
    fn push(&mut self, words: &[u32]) {
        for word in words {
            self.aes.write_register(CMD_FIFO, *word);
        }
    }

    fn high(&self) -> bool {
        self.line.0.load(Ordering::SeqCst)
    }
}

fn be_words(bytes: &[u8]) -> Vec<u32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|word| u32::from_be_bytes(*word))
        .collect()
}

fn set_key(slot: u32, select: u32, len: u32, encrypt: bool, mode: u32) -> u32 {
    (OP_SET_KEY << OPCODE_SHIFT)
        | (slot << KEY_SLOT_SHIFT)
        | (select << KEY_SELECT_SHIFT)
        | (len << KEY_LEN_SHIFT)
        | if encrypt { KEY_ENCRYPT } else { 0 }
        | (mode << KEY_MODE_SHIFT)
}

fn crypt(key_slot: u32, iv_slot: u32, len: u32) -> u32 {
    (OP_CRYPT << OPCODE_SHIFT)
        | (key_slot << KEY_SLOT_SHIFT)
        | (iv_slot << CRYPT_IV_SLOT_SHIFT)
        | len
}

/// The status says the seeded bits from power-on: the 13.5 kernel waits
/// for all of them before it starts the device.
#[test]
fn the_status_says_seeded_from_power_on() {
    let bench = bench();
    assert_eq!(bench.aes.read_register(STATUS), 0x7f << 7);
    assert_eq!(
        bench.aes.read_register(FIFO_STATUS),
        FIFO_EMPTY,
        "an empty FIFO"
    );
    assert_eq!(bench.aes.read_register(CONTROL), 0);
}

/// A software key in CBC over two blocks: the result at the destination
/// is the standard's, the slot's IV is the last block, and GET_IV writes
/// it where its word says.
#[test]
fn a_software_key_encrypts_in_cbc_and_get_iv_writes_the_next_iv() {
    let mut bench = bench();
    let plain = hex("6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e51");
    let (source, destination, iv_at) = (0x140usize, 0x2a0usize, 0x410usize);
    bench.memory.lock()[source..source + 32].copy_from_slice(&plain);
    bench.aes.write_register(CONTROL, CONTROL_START);
    assert_eq!(bench.aes.read_register(CONTROL), CONTROL_START);

    let mut words = vec![set_key(0, SELECT_SOFTWARE, 0, true, 1)];
    words.extend(be_words(&hex("2b7e151628aed2a6abf7158809cf4f3c")));
    words.push((OP_SET_IV << OPCODE_SHIFT) | (2 << IV_SLOT_SHIFT));
    words.extend(be_words(&hex("000102030405060708090a0b0c0d0e0f")));
    words.extend([crypt(0, 2, 32), 0, source as u32, destination as u32]);
    words.extend([
        (OP_GET_IV << OPCODE_SHIFT) | (2 << IV_SLOT_SHIFT),
        iv_at as u32,
    ]);
    bench.push(&words);

    let memory = bench.memory.lock();
    assert_eq!(
        memory[destination..destination + 32],
        hex("7649abac8119b246cee98e9b12e9197d5086cb9b507219ee95db113a917678b2")
    );
    assert_eq!(memory[source..source + 32], plain, "the source stays");
    assert_eq!(
        memory[iv_at..iv_at + 16],
        hex("5086cb9b507219ee95db113a917678b2")
    );
    drop(memory);
    assert_eq!(bench.aes.read_register(FIFO_STATUS), FIFO_EMPTY);
    assert_eq!(bench.aes.read_register(IRQ_STATUS), 0);
}

/// A key of the hardware takes no key words, is ours, differs by its
/// selector, and decrypts what it encrypted.
#[test]
fn a_hardware_key_is_a_key_of_ours_by_its_selector() {
    let mut bench = bench();
    let plain = *b"two blocks of ours, thirty-two b";
    let at = 0x80usize;
    bench.aes.write_register(CONTROL, CONTROL_START);
    let mut results = Vec::new();
    for select in [SELECT_UID, SELECT_GID0, SELECT_GID1] {
        bench.memory.lock()[at..at + 32].copy_from_slice(&plain);
        // AES-192 in ECB over two blocks, in place.
        bench.push(&[set_key(1, select, 1, true, 0)]);
        bench.push(&[crypt(1, 0, 32), 0, at as u32, at as u32]);
        let result = bench.memory.lock()[at..at + 32].to_vec();
        let mut expected = plain;
        cipher::crypt(
            &Key::new(&hardware_key(select)[..24]).unwrap(),
            Mode::Ecb,
            true,
            &mut [0; 16],
            &mut expected,
        );
        assert_eq!(result, expected);
        bench.push(&[set_key(1, select, 1, false, 0)]);
        bench.push(&[crypt(1, 0, 32), 0, at as u32, at as u32]);
        assert_eq!(bench.memory.lock()[at..at + 32], plain);
        results.push(result);
    }
    assert_ne!(results[0], results[1]);
    assert_ne!(results[1], results[2]);
    assert_ne!(results[0], results[2]);
}

/// A barrier with its interrupt bit sets FLAG; the line is high while the
/// bit is enabled, and a write of 1 clears it. A barrier without the bit
/// sets nothing.
#[test]
fn a_barrier_with_its_interrupt_bit_raises_the_line_until_it_is_cleared() {
    let mut bench = bench();
    bench.aes.write_register(CONTROL, CONTROL_START);
    bench.push(&[OP_BARRIER << OPCODE_SHIFT]);
    assert_eq!(bench.aes.read_register(IRQ_STATUS), 0);
    bench.push(&[(OP_BARRIER << OPCODE_SHIFT) | BARRIER_IRQ]);
    assert_eq!(bench.aes.read_register(IRQ_STATUS), IRQ_FLAG);
    assert!(!bench.high(), "not enabled yet");
    bench
        .aes
        .write_register(IRQ_ENABLE, IRQ_FLAG | IRQ_UNKNOWN_COMMAND);
    assert_eq!(
        bench.aes.read_register(IRQ_ENABLE),
        IRQ_FLAG | IRQ_UNKNOWN_COMMAND
    );
    assert!(bench.high());
    bench.aes.write_register(IRQ_STATUS, IRQ_FLAG);
    assert_eq!(bench.aes.read_register(IRQ_STATUS), 0);
    assert!(!bench.high());
}

/// Card MC6z, stop Y9: the register at +0x30 reads the bits below the
/// interrupt bit of the last BARRIER that raised the interrupt. A BARRIER
/// without the bit leaves it, a reset clears it, and a snapshot keeps it.
/// The tags are numbers of ours.
#[test]
fn the_barrier_register_reads_the_bits_of_the_last_barrier_with_the_interrupt() {
    let (first, second, silent) = (0x0012_3456, 0x0065_4321, 0x0000_0777);
    let barrier = |bits: u32| (OP_BARRIER << OPCODE_SHIFT) | bits;
    let mut bench = bench();
    bench.aes.write_register(CONTROL, CONTROL_START);
    assert_eq!(bench.aes.read_register(BARRIER_TAG), 0);
    bench.push(&[barrier(silent)]);
    assert_eq!(bench.aes.read_register(BARRIER_TAG), 0);
    bench.push(&[barrier(BARRIER_IRQ | first)]);
    assert_eq!(bench.aes.read_register(IRQ_STATUS), IRQ_FLAG);
    assert_eq!(bench.aes.read_register(BARRIER_TAG), first);
    // The ack of the interrupt and a BARRIER without the bit leave it.
    bench.aes.write_register(IRQ_STATUS, IRQ_FLAG);
    bench.push(&[barrier(silent)]);
    assert_eq!(bench.aes.read_register(BARRIER_TAG), first);
    bench.push(&[barrier(BARRIER_IRQ | second)]);
    assert_eq!(bench.aes.read_register(BARRIER_TAG), second);
    // A write of the register changes nothing.
    bench.aes.write_register(BARRIER_TAG, silent);
    assert_eq!(bench.aes.read_register(BARRIER_TAG), second);

    let saved = bench.aes.save_state().unwrap();
    bench.aes.write_register(CONTROL, CONTROL_RESET);
    assert_eq!(bench.aes.read_register(BARRIER_TAG), 0);
    bench.aes.restore_state(&saved).unwrap();
    assert_eq!(bench.aes.read_register(BARRIER_TAG), second);
}

/// The FIFO holds its words while the device is stopped, says its level,
/// and runs them at the start. CLEAR_FIFO drops them.
#[test]
fn the_fifo_holds_its_words_until_the_start() {
    let mut bench = bench();
    bench.aes.write_register(IRQ_ENABLE, IRQ_FLAG);
    bench.push(&[(OP_BARRIER << OPCODE_SHIFT) | BARRIER_IRQ]);
    assert_eq!(bench.aes.read_register(FIFO_STATUS), 1 << FIFO_LEVEL_SHIFT);
    assert!(!bench.high());
    bench.aes.write_register(CONTROL, CONTROL_CLEAR_FIFO);
    assert_eq!(bench.aes.read_register(FIFO_STATUS), FIFO_EMPTY);
    bench.aes.write_register(CONTROL, CONTROL_START);
    assert!(!bench.high(), "the cleared barrier did not run");

    bench.aes.write_register(CONTROL, CONTROL_STOP);
    bench.push(&[(OP_BARRIER << OPCODE_SHIFT) | BARRIER_IRQ]);
    assert!(!bench.high());
    bench.aes.write_register(CONTROL, CONTROL_START);
    assert!(bench.high());

    // A command runs when its last word is in: the IV's fourth.
    bench.push(&[(OP_SET_IV << OPCODE_SHIFT) | (3 << IV_SLOT_SHIFT), 1, 2, 3]);
    assert_eq!(bench.aes.read_register(FIFO_STATUS), 4 << FIFO_LEVEL_SHIFT);
    bench.push(&[4]);
    assert_eq!(bench.aes.read_register(FIFO_STATUS), FIFO_EMPTY);

    // A stopped FIFO is full at its size and then says the overflow.
    bench.aes.write_register(CONTROL, CONTROL_STOP);
    bench.aes.write_register(IRQ_STATUS, u32::MAX);
    bench.push(&vec![OP_BARRIER << OPCODE_SHIFT; FIFO_WORDS]);
    assert_ne!(bench.aes.read_register(FIFO_STATUS) & FIFO_FULL, 0);
    assert_eq!(bench.aes.read_register(IRQ_STATUS), 0);
    bench.push(&[OP_BARRIER << OPCODE_SHIFT]);
    assert_eq!(bench.aes.read_register(IRQ_STATUS), IRQ_FIFO_OVERFLOW);
}

/// What the model refuses: an opcode it does not have, a length that is
/// no multiple of a block, a nonzero word of upper address bits, and a
/// slot with no key. None writes the destination.
#[test]
fn the_model_refuses_what_it_does_not_have() {
    let mut bench = bench();
    bench.aes.write_register(CONTROL, CONTROL_START);
    let at = 0x200usize;

    bench.push(&[7 << OPCODE_SHIFT]);
    assert_eq!(bench.aes.read_register(IRQ_STATUS), IRQ_UNKNOWN_COMMAND);
    bench.aes.write_register(IRQ_STATUS, u32::MAX);

    // No key in slot 0 and none in slot 1.
    bench.push(&[crypt(0, 0, 48), 0, at as u32, at as u32]);
    assert_eq!(bench.aes.read_register(IRQ_STATUS), IRQ_KEY0_EMPTY);
    bench.push(&[crypt(1, 0, 48), 0, at as u32, at as u32]);
    assert_eq!(
        bench.aes.read_register(IRQ_STATUS),
        IRQ_KEY0_EMPTY | IRQ_KEY1_EMPTY
    );
    bench.aes.write_register(IRQ_STATUS, u32::MAX);

    // A key selector past the three keys of the hardware leaves the slot
    // empty, and so does the mode 3.
    bench.push(&[set_key(0, 5, 0, true, 0)]);
    bench.push(&[crypt(0, 0, 48), 0, at as u32, at as u32]);
    assert_eq!(bench.aes.read_register(IRQ_STATUS), IRQ_KEY0_EMPTY);
    bench.aes.write_register(IRQ_STATUS, u32::MAX);
    bench.push(&[set_key(0, SELECT_UID, 0, true, 3)]);
    bench.push(&[crypt(0, 0, 48), 0, at as u32, at as u32]);
    assert_eq!(bench.aes.read_register(IRQ_STATUS), IRQ_KEY0_EMPTY);
    bench.aes.write_register(IRQ_STATUS, u32::MAX);

    bench.push(&[set_key(0, SELECT_UID, 0, true, 0)]);
    bench.push(&[crypt(0, 0, 24), 0, at as u32, at as u32]);
    assert_eq!(bench.aes.read_register(IRQ_STATUS), IRQ_UNKNOWN_COMMAND);
    bench.aes.write_register(IRQ_STATUS, u32::MAX);
    bench.push(&[crypt(0, 0, 48), 1, at as u32, at as u32]);
    assert_eq!(bench.aes.read_register(IRQ_STATUS), IRQ_UNKNOWN_COMMAND);
    assert!(bench.memory.lock().iter().all(|byte| *byte == 0));

    // An address outside the memory writes nothing and sets nothing.
    bench.aes.write_register(IRQ_STATUS, u32::MAX);
    bench.push(&[crypt(0, 0, 48), 0, MEMORY as u32, at as u32]);
    assert_eq!(bench.aes.read_register(IRQ_STATUS), 0);
    assert!(bench.memory.lock().iter().all(|byte| *byte == 0));
}

/// A reset by CONTROL and a reset of the machine bring the power-on
/// state; a snapshot brings back the slots, the FIFO and the line.
#[test]
fn a_reset_clears_the_device_and_a_snapshot_restores_it() {
    let mut bench = bench();
    bench.aes.write_register(CONTROL, CONTROL_START);
    bench.aes.write_register(IRQ_ENABLE, IRQ_FLAG);
    bench.aes.write_register(UNNAMED_20, 0x55);
    bench.push(&[set_key(1, SELECT_GID0, 2, true, 2)]);
    bench.push(&[
        (OP_SET_IV << OPCODE_SHIFT) | (3 << IV_SLOT_SHIFT),
        9,
        8,
        7,
        6,
    ]);
    bench.push(&[(OP_BARRIER << OPCODE_SHIFT) | BARRIER_IRQ]);
    // Half a command stays in the FIFO.
    bench.push(&[crypt(1, 3, 32), 0]);
    assert!(bench.high());
    let saved = bench.aes.save_state().unwrap();

    bench.aes.write_register(CONTROL, CONTROL_RESET);
    assert!(!bench.high());
    assert_eq!(bench.aes.read_register(IRQ_ENABLE), 0);
    assert_eq!(bench.aes.read_register(UNNAMED_20), 0);
    assert_eq!(bench.aes.read_register(FIFO_STATUS), FIFO_EMPTY);
    assert_eq!(bench.aes.read_register(CONTROL), 0);

    bench.aes.restore_state(&saved).unwrap();
    assert!(bench.high());
    assert_eq!(bench.aes.read_register(UNNAMED_20), 0x55);
    assert_eq!(bench.aes.read_register(FIFO_STATUS), 2 << FIFO_LEVEL_SHIFT);
    // The rest of the command runs with the restored key and counter.
    let at = 0x300usize;
    bench.push(&[at as u32, at as u32]);
    let mut expected = [0u8; 32];
    let mut counter = [0u8; 16];
    counter[..4].copy_from_slice(&9u32.to_be_bytes());
    counter[4..8].copy_from_slice(&8u32.to_be_bytes());
    counter[8..12].copy_from_slice(&7u32.to_be_bytes());
    counter[12..].copy_from_slice(&6u32.to_be_bytes());
    cipher::crypt(
        &Key::new(&hardware_key(SELECT_GID0)).unwrap(),
        Mode::Ctr,
        true,
        &mut counter,
        &mut expected,
    );
    assert_eq!(bench.memory.lock()[at..at + 32], expected);

    Resettable::reset(&mut bench.aes).unwrap();
    assert!(!bench.high());
    assert_eq!(bench.aes.read_register(IRQ_STATUS), 0);

    // A state with a key of no AES length is refused.
    let mut broken: serde_json::Value = serde_json::from_slice(&saved).unwrap();
    broken["keys"][1]["key"] = serde_json::json!([1, 2, 3]);
    assert!(
        bench
            .aes
            .restore_state(&serde_json::to_vec(&broken).unwrap())
            .is_err()
    );
}
