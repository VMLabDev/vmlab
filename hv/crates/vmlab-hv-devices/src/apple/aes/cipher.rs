//! AES for the model of the AES accelerator: the block cipher of FIPS 197
//! with keys of 128, 192 and 256 bits, and the modes ECB, CBC and CTR of
//! NIST SP 800-38A. Written from the two standards. It is a model's
//! cipher: no constant time, no hardware instructions.

/// The bytes of a block.
pub const BLOCK: usize = 16;

/// The multiplication by x in GF(2^8) with the polynomial of FIPS 197.
const fn xtime(value: u8) -> u8 {
    (value << 1) ^ if value & 0x80 != 0 { 0x1b } else { 0 }
}

/// The product of two elements of GF(2^8).
const fn mul(mut a: u8, mut b: u8) -> u8 {
    let mut product = 0;
    while b != 0 {
        if b & 1 != 0 {
            product ^= a;
        }
        a = xtime(a);
        b >>= 1;
    }
    product
}

/// The S-box of FIPS 197, 5.1.1: the inverse in GF(2^8), then the affine
/// transformation.
const fn sbox() -> [u8; 256] {
    let mut table = [0u8; 256];
    let mut value = 0usize;
    while value < 256 {
        // The inverse is the 254th power; 0 stays 0.
        let mut inverse = 1u8;
        let mut count = 0;
        while count < 254 {
            inverse = mul(inverse, value as u8);
            count += 1;
        }
        if value == 0 {
            inverse = 0;
        }
        table[value] = inverse
            ^ inverse.rotate_left(1)
            ^ inverse.rotate_left(2)
            ^ inverse.rotate_left(3)
            ^ inverse.rotate_left(4)
            ^ 0x63;
        value += 1;
    }
    table
}

const fn inverse_sbox(forward: &[u8; 256]) -> [u8; 256] {
    let mut table = [0u8; 256];
    let mut value = 0usize;
    while value < 256 {
        table[forward[value] as usize] = value as u8;
        value += 1;
    }
    table
}

const SBOX: [u8; 256] = sbox();
const INVERSE_SBOX: [u8; 256] = inverse_sbox(&SBOX);

/// A key schedule: the round keys of a key of 16, 24 or 32 bytes.
#[derive(Clone)]
pub struct Key {
    round_keys: Vec<[u8; BLOCK]>,
}

impl Key {
    /// The schedule of `key` (FIPS 197, 5.2). `None`: not 16, 24 or 32
    /// bytes.
    pub fn new(key: &[u8]) -> Option<Self> {
        let words = match key.len() {
            16 | 24 | 32 => key.len() / 4,
            _ => return None,
        };
        let rounds = words + 6;
        let mut schedule: Vec<[u8; 4]> = key
            .chunks_exact(4)
            .map(|word| [word[0], word[1], word[2], word[3]])
            .collect();
        let mut rcon = 1u8;
        for index in words..4 * (rounds + 1) {
            let mut word = schedule[index - 1];
            if index % words == 0 {
                word.rotate_left(1);
                word = word.map(|byte| SBOX[byte as usize]);
                word[0] ^= rcon;
                rcon = xtime(rcon);
            } else if words > 6 && index % words == 4 {
                word = word.map(|byte| SBOX[byte as usize]);
            }
            let before = schedule[index - words];
            schedule.push([
                word[0] ^ before[0],
                word[1] ^ before[1],
                word[2] ^ before[2],
                word[3] ^ before[3],
            ]);
        }
        let round_keys = schedule
            .chunks_exact(4)
            .map(|words| {
                let mut round_key = [0u8; BLOCK];
                for (column, word) in words.iter().enumerate() {
                    round_key[4 * column..4 * column + 4].copy_from_slice(word);
                }
                round_key
            })
            .collect();
        Some(Self { round_keys })
    }

    fn add(state: &mut [u8; BLOCK], round_key: &[u8; BLOCK]) {
        for (byte, key) in state.iter_mut().zip(round_key) {
            *byte ^= key;
        }
    }

    /// Encrypt one block (FIPS 197, 5.1). The state is in the order of
    /// the bytes: column c holds the bytes 4c to 4c+3.
    pub fn encrypt_block(&self, block: &mut [u8; BLOCK]) {
        let last = self.round_keys.len() - 1;
        Self::add(block, &self.round_keys[0]);
        for round in 1..=last {
            let mut next = [0u8; BLOCK];
            // SubBytes and ShiftRows: row r moves left by r columns.
            for column in 0..4 {
                for row in 0..4 {
                    next[4 * column + row] = SBOX[block[4 * ((column + row) % 4) + row] as usize];
                }
            }
            if round != last {
                for column in next.chunks_exact_mut(4) {
                    let [a, b, c, d] = [column[0], column[1], column[2], column[3]];
                    column[0] = mul(a, 2) ^ mul(b, 3) ^ c ^ d;
                    column[1] = a ^ mul(b, 2) ^ mul(c, 3) ^ d;
                    column[2] = a ^ b ^ mul(c, 2) ^ mul(d, 3);
                    column[3] = mul(a, 3) ^ b ^ c ^ mul(d, 2);
                }
            }
            Self::add(&mut next, &self.round_keys[round]);
            *block = next;
        }
    }

    /// Decrypt one block (FIPS 197, 5.3).
    pub fn decrypt_block(&self, block: &mut [u8; BLOCK]) {
        let last = self.round_keys.len() - 1;
        Self::add(block, &self.round_keys[last]);
        for round in (0..last).rev() {
            let mut next = [0u8; BLOCK];
            // InvShiftRows and InvSubBytes: row r moves right by r columns.
            for column in 0..4 {
                for row in 0..4 {
                    next[4 * ((column + row) % 4) + row] =
                        INVERSE_SBOX[block[4 * column + row] as usize];
                }
            }
            Self::add(&mut next, &self.round_keys[round]);
            if round != 0 {
                for column in next.chunks_exact_mut(4) {
                    let [a, b, c, d] = [column[0], column[1], column[2], column[3]];
                    column[0] = mul(a, 14) ^ mul(b, 11) ^ mul(c, 13) ^ mul(d, 9);
                    column[1] = mul(a, 9) ^ mul(b, 14) ^ mul(c, 11) ^ mul(d, 13);
                    column[2] = mul(a, 13) ^ mul(b, 9) ^ mul(c, 14) ^ mul(d, 11);
                    column[3] = mul(a, 11) ^ mul(b, 13) ^ mul(c, 9) ^ mul(d, 14);
                }
            }
            *block = next;
        }
    }
}

/// A mode of operation of SP 800-38A.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Mode {
    Ecb,
    Cbc,
    Ctr,
}

/// Run `data`, whole blocks, through `key` in `mode`, in place. `iv` is
/// the chaining value of CBC or the counter block of CTR, and holds the
/// next one afterwards; ECB leaves it. CTR is its own inverse, so
/// `encrypt` does not matter there.
pub fn crypt(key: &Key, mode: Mode, encrypt: bool, iv: &mut [u8; BLOCK], data: &mut [u8]) {
    debug_assert!(data.len().is_multiple_of(BLOCK));
    for chunk in data.chunks_exact_mut(BLOCK) {
        let block: &mut [u8; BLOCK] = chunk.try_into().expect("a whole block");
        match (mode, encrypt) {
            (Mode::Ecb, true) => key.encrypt_block(block),
            (Mode::Ecb, false) => key.decrypt_block(block),
            (Mode::Cbc, true) => {
                Key::add(block, iv);
                key.encrypt_block(block);
                *iv = *block;
            }
            (Mode::Cbc, false) => {
                let next = *block;
                key.decrypt_block(block);
                Key::add(block, iv);
                *iv = next;
            }
            (Mode::Ctr, _) => {
                let mut stream = *iv;
                key.encrypt_block(&mut stream);
                Key::add(block, &stream);
                // The counter block is one big-endian number.
                for byte in iv.iter_mut().rev() {
                    *byte = byte.wrapping_add(1);
                    if *byte != 0 {
                        break;
                    }
                }
            }
        }
    }
}
