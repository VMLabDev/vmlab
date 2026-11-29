//! The instructions of the `SHA3` set of Armv8.2 (I7 and L8 of
//! phase-aarch64-v8x): `EOR3`, `BCAX`, `RAX1` and `XAR`, which Keccak
//! (FIPS 202) is built from, and the four SHA-512 steps (FIPS 180-4). LLVM
//! has no feature `SHA512`: its `SHA3` holds both.
//!
//! Each is a pure function of up to three 128-bit values and is a helper of
//! its own. A 64-bit lane `i` of a vector is the word `i` of a SHA-512
//! value.
//!
//! Sources read: the published algorithms, FIPS 180-4 and FIPS 202, and the
//! published definitions of the instructions, from the author's memory. The
//! tests run the known answers of both standards through these functions,
//! as a guest computes them, and the lockstep against QEMU checks each
//! register. Not read: QEMU's source, Arm's ASL or pseudocode (3d:X1, X2).

use vmlab_hv_tcg_ir::native::{Effects, Helper, HelperFn};

/// One instruction of the set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Sha3 {
    /// `(n, m, a)`: `n ^ m ^ a`.
    Eor3,
    /// `(n, m, a)`: `n ^ (m & !a)`.
    Bcax,
    /// `(n, m, -)`: each lane `n ^ rol(m, 1)`.
    Rax1,
    /// `(n, m, amount)`: each lane `ror(n ^ m, amount)`.
    Xar,
    /// `(d, n, m)`: two rounds of the first half of SHA-512.
    Sha512H,
    /// `(d, n, m)`: two rounds of the second half.
    Sha512H2,
    /// `(d, n, -)`: the sigma0 part of the schedule.
    Sha512Su0,
    /// `(d, n, m)`: the sigma1 part of the schedule.
    Sha512Su1,
}

impl Sha3 {
    pub const ALL: [Self; 8] = [
        Self::Eor3,
        Self::Bcax,
        Self::Rax1,
        Self::Xar,
        Self::Sha512H,
        Self::Sha512H2,
        Self::Sha512Su0,
        Self::Sha512Su1,
    ];
}

fn low(value: u128) -> u64 {
    value as u64
}

fn high(value: u128) -> u64 {
    (value >> 64) as u64
}

fn join(high: u64, low: u64) -> u128 {
    u128::from(high) << 64 | u128::from(low)
}

/// `f` on each 64-bit lane of `x` and `y`.
fn lanes(x: u128, y: u128, f: impl Fn(u64, u64) -> u64) -> u128 {
    join(f(high(x), high(y)), f(low(x), low(y)))
}

fn big_sigma0(x: u64) -> u64 {
    x.rotate_right(28) ^ x.rotate_right(34) ^ x.rotate_right(39)
}

fn big_sigma1(x: u64) -> u64 {
    x.rotate_right(14) ^ x.rotate_right(18) ^ x.rotate_right(41)
}

fn small_sigma0(x: u64) -> u64 {
    x.rotate_right(1) ^ x.rotate_right(8) ^ (x >> 7)
}

fn small_sigma1(x: u64) -> u64 {
    x.rotate_right(19) ^ x.rotate_right(61) ^ (x >> 6)
}

fn choose(e: u64, f: u64, g: u64) -> u64 {
    (e & f) ^ (!e & g)
}

fn majority(a: u64, b: u64, c: u64) -> u64 {
    (a & b) ^ (a & c) ^ (b & c)
}

/// Run `operation` on the three values of its instruction.
pub fn sha3(operation: Sha3, x: u128, y: u128, z: u128) -> u128 {
    match operation {
        Sha3::Eor3 => x ^ y ^ z,
        Sha3::Bcax => x ^ (y & !z),
        Sha3::Rax1 => lanes(x, y, |n, m| n ^ m.rotate_left(1)),
        Sha3::Xar => {
            let amount = (z & 63) as u32;
            lanes(x, y, |n, m| (n ^ m).rotate_right(amount))
        }
        // `d` holds h + K + W of two rounds, the round in the upper half
        // first. `m` holds e above and d below, `n` g above and f below.
        Sha3::Sha512H => {
            let (d, n, m) = (x, y, z);
            let e = high(m);
            let first = choose(e, low(n), high(n))
                .wrapping_add(big_sigma1(e))
                .wrapping_add(high(d));
            // The e of the next round.
            let next = first.wrapping_add(low(m));
            let second = choose(next, e, low(n))
                .wrapping_add(big_sigma1(next))
                .wrapping_add(low(d));
            join(first, second)
        }
        // `d` holds T1 of two rounds, `m` b above and a below, `n` c below.
        Sha3::Sha512H2 => {
            let (d, n, m) = (x, y, z);
            let (a, b) = (low(m), high(m));
            let first = majority(low(n), b, a)
                .wrapping_add(big_sigma0(a))
                .wrapping_add(high(d));
            let second = majority(first, a, b)
                .wrapping_add(big_sigma0(first))
                .wrapping_add(low(d));
            join(first, second)
        }
        // `d` holds W[t-16] below and W[t-15] above, `n` W[t-14] below.
        Sha3::Sha512Su0 => {
            let (d, n) = (x, y);
            join(
                high(d).wrapping_add(small_sigma0(low(n))),
                low(d).wrapping_add(small_sigma0(high(d))),
            )
        }
        // `n` holds W[t-2] and W[t-1], `m` W[t-7] and W[t-6].
        Sha3::Sha512Su1 => {
            let (d, n, m) = (x, y, z);
            lanes(d, lanes(n, m, |n, m| small_sigma1(n).wrapping_add(m)), |d, s| {
                d.wrapping_add(s)
            })
        }
    }
}

fn pure<const OP: u8>(args: &[u128]) -> u128 {
    sha3(Sha3::ALL[usize::from(OP)], args[0], args[1], args[2])
}

const fn helper(name: &'static str, function: fn(&[u128]) -> u128) -> Helper {
    Helper {
        name,
        args: 3,
        results: 1,
        effects: Effects::NONE,
        function: HelperFn::Pure(function),
    }
}

/// One helper for each operation, in the order of `Sha3::ALL`.
pub static HELPERS: [Helper; 8] = [
    helper("eor3", pure::<0>),
    helper("bcax", pure::<1>),
    helper("rax1", pure::<2>),
    helper("xar", pure::<3>),
    helper("sha512h", pure::<4>),
    helper("sha512h2", pure::<5>),
    helper("sha512su0", pure::<6>),
    helper("sha512su1", pure::<7>),
];

/// The helper of `operation`.
pub fn helper_of(operation: Sha3) -> &'static Helper {
    &HELPERS[operation as usize]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The round constants of SHA-512 (FIPS 180-4, 4.2.3): the first 64
    /// bits of the fractional parts of the cube roots of the first 80
    /// primes.
    const K: [u64; 80] = [
        0x428a2f98d728ae22,
        0x7137449123ef65cd,
        0xb5c0fbcfec4d3b2f,
        0xe9b5dba58189dbbc,
        0x3956c25bf348b538,
        0x59f111f1b605d019,
        0x923f82a4af194f9b,
        0xab1c5ed5da6d8118,
        0xd807aa98a3030242,
        0x12835b0145706fbe,
        0x243185be4ee4b28c,
        0x550c7dc3d5ffb4e2,
        0x72be5d74f27b896f,
        0x80deb1fe3b1696b1,
        0x9bdc06a725c71235,
        0xc19bf174cf692694,
        0xe49b69c19ef14ad2,
        0xefbe4786384f25e3,
        0x0fc19dc68b8cd5b5,
        0x240ca1cc77ac9c65,
        0x2de92c6f592b0275,
        0x4a7484aa6ea6e483,
        0x5cb0a9dcbd41fbd4,
        0x76f988da831153b5,
        0x983e5152ee66dfab,
        0xa831c66d2db43210,
        0xb00327c898fb213f,
        0xbf597fc7beef0ee4,
        0xc6e00bf33da88fc2,
        0xd5a79147930aa725,
        0x06ca6351e003826f,
        0x142929670a0e6e70,
        0x27b70a8546d22ffc,
        0x2e1b21385c26c926,
        0x4d2c6dfc5ac42aed,
        0x53380d139d95b3df,
        0x650a73548baf63de,
        0x766a0abb3c77b2a8,
        0x81c2c92e47edaee6,
        0x92722c851482353b,
        0xa2bfe8a14cf10364,
        0xa81a664bbc423001,
        0xc24b8b70d0f89791,
        0xc76c51a30654be30,
        0xd192e819d6ef5218,
        0xd69906245565a910,
        0xf40e35855771202a,
        0x106aa07032bbd1b8,
        0x19a4c116b8d2d0c8,
        0x1e376c085141ab53,
        0x2748774cdf8eeb99,
        0x34b0bcb5e19b48a8,
        0x391c0cb3c5c95a63,
        0x4ed8aa4ae3418acb,
        0x5b9cca4f7763e373,
        0x682e6ff3d6b2b8a3,
        0x748f82ee5defb2fc,
        0x78a5636f43172f60,
        0x84c87814a1f0ab72,
        0x8cc702081a6439ec,
        0x90befffa23631e28,
        0xa4506cebde82bde9,
        0xbef9a3f7b2c67915,
        0xc67178f2e372532b,
        0xca273eceea26619c,
        0xd186b8c721c0c207,
        0xeada7dd6cde0eb1e,
        0xf57d4f7fee6ed178,
        0x06f067aa72176fba,
        0x0a637dc5a2c898a6,
        0x113f9804bef90dae,
        0x1b710b35131c471b,
        0x28db77f523047d84,
        0x32caab7b40c72493,
        0x3c9ebe0a15c9bebc,
        0x431d67c49c100d4c,
        0x4cc5d4becb3e42b6,
        0x597f299cfc657e2a,
        0x5fcb6fab3ad6faec,
        0x6c44198c4a475817,
    ];

    /// The initial hash value of SHA-512 (FIPS 180-4, 5.3.5).
    const H0: [u64; 8] = [
        0x6a09e667f3bcc908,
        0xbb67ae8584caa73b,
        0x3c6ef372fe94f82b,
        0xa54ff53a5f1d36f1,
        0x510e527fade682d1,
        0x9b05688c2b3e6c1f,
        0x1f83d9abfb41bd6b,
        0x5be0cd19137e2179,
    ];

    /// One padded block of a message of fewer than 112 bytes, as sixteen
    /// big-endian words.
    fn block(message: &[u8]) -> [u64; 16] {
        let mut bytes = [0u8; 128];
        bytes[..message.len()].copy_from_slice(message);
        bytes[message.len()] = 0x80;
        bytes[120..].copy_from_slice(&(message.len() as u64 * 8).to_be_bytes());
        std::array::from_fn(|index| {
            u64::from_be_bytes(bytes[8 * index..8 * index + 8].try_into().unwrap())
        })
    }

    /// SHA-512 of one block, computed with the four instructions as a guest
    /// does: the schedule two words at a time with `SHA512SU0` and
    /// `SHA512SU1`, and two rounds at a time with `SHA512H` and `SHA512H2`.
    fn sha512_by_instructions(message: &[u8]) -> [u64; 8] {
        let words = block(message);
        let mut w: Vec<u64> = words.to_vec();
        // W[t] and W[t+1] for t = 16, 18, ... 78.
        while w.len() < 80 {
            let t = w.len();
            let partial = sha3(
                Sha3::Sha512Su0,
                join(w[t - 15], w[t - 16]),
                join(0, w[t - 14]),
                0,
            );
            let next = sha3(
                Sha3::Sha512Su1,
                partial,
                join(w[t - 1], w[t - 2]),
                join(w[t - 6], w[t - 7]),
            );
            w.push(low(next));
            w.push(high(next));
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = H0;
        for t in (0..80).step_by(2) {
            let sums = join(
                h.wrapping_add(K[t]).wrapping_add(w[t]),
                g.wrapping_add(K[t + 1]).wrapping_add(w[t + 1]),
            );
            let t1 = sha3(Sha3::Sha512H, sums, join(g, f), join(e, d));
            let e1 = high(t1).wrapping_add(d);
            let e2 = low(t1).wrapping_add(c);
            let new_a = sha3(Sha3::Sha512H2, t1, join(0, c), join(b, a));
            (h, g, f, e) = (f, e, e1, e2);
            (d, c, b, a) = (b, a, high(new_a), low(new_a));
        }
        let state = [a, b, c, d, e, f, g, h];
        std::array::from_fn(|index| state[index].wrapping_add(H0[index]))
    }

    #[test]
    fn sha512_of_the_examples_of_fips_180_4() {
        // "abc" and the empty message (the examples of the NIST CSRC page
        // for FIPS 180-4).
        assert_eq!(
            sha512_by_instructions(b"abc"),
            [
                0xddaf35a193617aba,
                0xcc417349ae204131,
                0x12e6fa4e89a97ea2,
                0x0a9eeee64b55d39a,
                0x2192992a274fc1a8,
                0x36ba3c23a3feebbd,
                0x454d4423643ce80e,
                0x2a9ac94fa54ca49f,
            ]
        );
        assert_eq!(
            sha512_by_instructions(b""),
            [
                0xcf83e1357eefb8bd,
                0xf1542850d66d8007,
                0xd620e4050b5715dc,
                0x83f4a921d36ce9ce,
                0x47d0d13c5d85f2b0,
                0xff8318d2877eec2f,
                0x63b931bd47417a81,
                0xa538327af927da3e,
            ]
        );
    }

    /// The round constants of Keccak-f[1600] (FIPS 202, 3.2.5).
    const RC: [u64; 24] = [
        0x0000000000000001,
        0x0000000000008082,
        0x800000000000808a,
        0x8000000080008000,
        0x000000000000808b,
        0x0000000080000001,
        0x8000000080008081,
        0x8000000000008009,
        0x000000000000008a,
        0x0000000000000088,
        0x0000000080008009,
        0x000000008000000a,
        0x000000008000808b,
        0x800000000000008b,
        0x8000000000008089,
        0x8000000000008003,
        0x8000000000008002,
        0x8000000000000080,
        0x000000000000800a,
        0x800000008000000a,
        0x8000000080008081,
        0x8000000000008080,
        0x0000000080000001,
        0x8000000080008008,
    ];

    /// The rotation of each lane in rho (FIPS 202, 3.2.2), by x + 5y.
    const RHO: [u32; 25] = [
        0, 1, 62, 28, 27, 36, 44, 6, 55, 20, 3, 10, 43, 25, 39, 41, 45, 15, 21, 8, 18, 2, 61, 56,
        14,
    ];

    /// Keccak-f[1600] on the lanes of the state by x + 5y, with each step
    /// made of the four instructions as a guest does it: theta with `EOR3`
    /// and `RAX1`, rho and pi with `XAR`, chi with `BCAX`. Every vector has
    /// the same lane in both halves, and both halves are checked.
    fn keccak_by_instructions(state: &mut [u64; 25]) {
        let v = |lane: u64| join(lane, lane);
        for rc in RC {
            let mut c = [0u128; 5];
            for x in 0..5 {
                let partial = sha3(Sha3::Eor3, v(state[x]), v(state[x + 5]), v(state[x + 10]));
                c[x] = sha3(Sha3::Eor3, partial, v(state[x + 15]), v(state[x + 20]));
            }
            let d: [u128; 5] =
                std::array::from_fn(|x| sha3(Sha3::Rax1, c[(x + 4) % 5], c[(x + 1) % 5], 0));
            // B[y, 2x + 3y] = rol(A[x, y] ^ D[x], r[x, y]): a rotation right
            // by 64 - r.
            let mut moved = [0u128; 25];
            for x in 0..5 {
                for y in 0..5 {
                    let amount = (64 - RHO[x + 5 * y]) % 64;
                    let to = y + 5 * ((2 * x + 3 * y) % 5);
                    moved[to] = sha3(Sha3::Xar, v(state[x + 5 * y]), d[x], u128::from(amount));
                }
            }
            for y in 0..5 {
                for x in 0..5 {
                    let value = sha3(
                        Sha3::Bcax,
                        moved[x + 5 * y],
                        moved[(x + 2) % 5 + 5 * y],
                        moved[(x + 1) % 5 + 5 * y],
                    );
                    assert_eq!(high(value), low(value));
                    state[x + 5 * y] = low(value);
                }
            }
            state[0] ^= rc;
        }
    }

    /// SHA3-256 of a message of fewer than 136 bytes (FIPS 202, 6.1): one
    /// block of the rate, the suffix 01 and the padding 10*1.
    fn sha3_256_by_instructions(message: &[u8]) -> [u8; 32] {
        let mut bytes = [0u8; 136];
        bytes[..message.len()].copy_from_slice(message);
        bytes[message.len()] ^= 0x06;
        bytes[135] ^= 0x80;
        let mut state = [0u64; 25];
        for (index, chunk) in bytes.chunks(8).enumerate() {
            state[index] ^= u64::from_le_bytes(chunk.try_into().unwrap());
        }
        keccak_by_instructions(&mut state);
        let mut digest = [0u8; 32];
        for (index, chunk) in digest.chunks_mut(8).enumerate() {
            chunk.copy_from_slice(&state[index].to_le_bytes());
        }
        digest
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn sha3_256_of_the_examples_of_fips_202() {
        // The examples of the NIST CSRC page for FIPS 202.
        assert_eq!(
            hex(&sha3_256_by_instructions(b"")),
            "a7ffc6f8bf1ed76651c14756a061d662f580ff4de43b49fa82d80a4b80f8434a"
        );
        assert_eq!(
            hex(&sha3_256_by_instructions(b"abc")),
            "3a985da74fe225b2045c172d6bd390bd855f086e3e9d525b46bfe24511431532"
        );
    }

    #[test]
    fn the_lane_operations_keep_their_lanes_apart() {
        let x = join(0x8000_0000_0000_0001, 0x0123_4567_89ab_cdef);
        let y = join(1, 0xffff_0000_ffff_0000);
        assert_eq!(
            sha3(Sha3::Rax1, 0, x, 0),
            join(3, 0x0246_8acf_1357_9bde)
        );
        assert_eq!(
            sha3(Sha3::Xar, x, y, 4),
            join(0x0800_0000_0000_0000, 0xf012_b456_7654_3210)
        );
        assert_eq!(sha3(Sha3::Xar, x, 0, 0), x);
        assert_eq!(sha3(Sha3::Bcax, x, u128::MAX, x), x ^ !x);
    }
}
