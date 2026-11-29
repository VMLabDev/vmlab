//! The crypto instructions of the 3d set (card C7): the seven format classes
//! of the `AES` and `SHA2` records that are not `PMULL` (14 records). Each
//! is one call of the pure helper of its operation in
//! `helpers::crypto::HELPERS` on the registers of the instruction (DESIGN.md
//! G3d, 3e DESIGN.md J13).
//!
//! Sources read (DESIGN.md "Sources"): S1, the generated tables of the LLVM
//! AArch64 records. S6, the lockstep against QEMU, which checks which
//! register holds what. No file of S2, S3 or S4 was opened for this file.
//! Not read: QEMU's source, Arm's ASL or pseudocode (X1, X2).

use super::{Builder, Lifted};
use crate::generated::decode::Record;
use crate::helpers::crypto::{Crypto, helper_of};
use crate::helpers::sha3::{self, Sha3};

/// The operation of a record, and whether it reads `Rd` and `Rm`.
pub fn plan(record: Record) -> Option<(Crypto, bool, bool)> {
    use Record::*;
    Some(match record {
        AESErr => (Crypto::AesE, true, false),
        AESDrr => (Crypto::AesD, true, false),
        AESMCrr => (Crypto::AesMc, false, false),
        AESIMCrr => (Crypto::AesImc, false, false),
        SHA1Crrr => (Crypto::Sha1C, true, true),
        SHA1Prrr => (Crypto::Sha1P, true, true),
        SHA1Mrrr => (Crypto::Sha1M, true, true),
        SHA1Hrr => (Crypto::Sha1H, false, false),
        SHA1SU0rrr => (Crypto::Sha1Su0, true, true),
        SHA1SU1rr => (Crypto::Sha1Su1, true, false),
        SHA256Hrrr => (Crypto::Sha256H, true, true),
        SHA256H2rrr => (Crypto::Sha256H2, true, true),
        SHA256SU0rr => (Crypto::Sha256Su0, true, false),
        SHA256SU1rrr => (Crypto::Sha256Su1, true, true),
        _ => return None,
    })
}

/// Lift the crypto instruction `word` of `record`.
pub fn lift(b: &mut Builder, record: Record, word: u32) -> Lifted {
    let Some((operation, reads_d, reads_m)) = plan(record) else {
        return Lifted::Unsupported;
    };
    let (rd, rn, rm) = (word & 31, (word >> 5) & 31, (word >> 16) & 31);
    let d = if reads_d { b.v(rd, 128) } else { b.imm(128, 0) };
    let n = b.v(rn, 128);
    let m = if reads_m { b.v(rm, 128) } else { b.imm(128, 0) };
    let result = b.call(128, helper_of(operation), &[d, n, m]);
    b.set_v(rd, 128, result);
    Lifted::Next
}

/// The instructions of the `SHA3` set (phase-aarch64-v8x I7, L8): the six
/// format classes `CryptoRRRR_16B`, `CryptoRRRTied`, `CryptoRRRTied_2D`,
/// `CryptoRRR_2D`, `CryptoRRRi6` and `CryptoRRTied_2D` (8 records). Each is
/// one call of the pure helper of its operation in `helpers::sha3`.
pub fn sha3_plan(record: Record) -> Option<Sha3> {
    use Record::*;
    Some(match record {
        EOR3 => Sha3::Eor3,
        BCAX => Sha3::Bcax,
        RAX1 => Sha3::Rax1,
        XAR => Sha3::Xar,
        SHA512H => Sha3::Sha512H,
        SHA512H2 => Sha3::Sha512H2,
        SHA512SU0 => Sha3::Sha512Su0,
        SHA512SU1 => Sha3::Sha512Su1,
        _ => return None,
    })
}

/// Lift the instruction `word` of a record of the `SHA3` set.
pub fn lift_sha3(b: &mut Builder, record: Record, word: u32) -> Lifted {
    let Some(operation) = sha3_plan(record) else {
        return Lifted::Unsupported;
    };
    let (rd, rn, rm) = (word & 31, (word >> 5) & 31, (word >> 16) & 31);
    let ra = (word >> 10) & 31;
    let args = match operation {
        Sha3::Eor3 | Sha3::Bcax => [b.v(rn, 128), b.v(rm, 128), b.v(ra, 128)],
        Sha3::Rax1 => [b.v(rn, 128), b.v(rm, 128), b.imm(128, 0)],
        Sha3::Xar => [
            b.v(rn, 128),
            b.v(rm, 128),
            b.imm(128, u64::from((word >> 10) & 63)),
        ],
        Sha3::Sha512Su0 => [b.v(rd, 128), b.v(rn, 128), b.imm(128, 0)],
        Sha3::Sha512H | Sha3::Sha512H2 | Sha3::Sha512Su1 => {
            [b.v(rd, 128), b.v(rn, 128), b.v(rm, 128)]
        }
    };
    let result = b.call(128, sha3::helper_of(operation), &args);
    b.set_v(rd, 128, result);
    Lifted::Next
}
