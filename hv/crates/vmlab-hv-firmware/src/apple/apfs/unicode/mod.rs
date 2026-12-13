//! The normalisation of a file name for the APFS name hash (AW6, card
//! MC12c-w1): canonical decomposition (NFD) and, on a case-insensitive
//! volume, case folding.
//!
//! Page 79 of the reference names NFD and nothing more. What a volume
//! does past that comes from apfsprogs (`apfsck/key.c`, `lib/unicode.c`,
//! read for facts by MQ13, nothing copied), facts U1 to U4 of [`FACTS`].
//! The tables are generated from the Unicode Character Database 9.0.0 by
//! `hv/scripts/apfs-unicode-tables.py` ([`tables`]). The result agrees with
//! apfsprogs' normaliser for every code point below U+100000 alone, in both
//! modes, but for the characters of [`fold_unsettled`] (U3), measured on
//! helios by card MC12c-w1; the test `the_normaliser_agrees_with_apfsprogs`
//! holds the digest of that measurement.

#[rustfmt::skip]
mod tables;

/// The facts of apfsprogs that the name hash takes (MQ13).
pub const FACTS: &[&str] = &[
    "U1 a case-insensitive volume folds each character of the decomposition with the full case folding of Unicode (status C and F: U+00DF folds to \"ss\"), and orders each run of characters of a nonzero combining class by that class after folding; a volume that is not case-insensitive decomposes alone (apfsck `dentry_hash`, `normalize_next`)",
    "U2 the tables are those of Unicode 9.0 (apfsprogs `lib/unicode.c`); a character that a later version decomposes or folds and 9.0 does not is hashed as itself",
    "U3 apfsprogs' normaliser does not end on 57 characters when it folds: U+1F80 to U+1FAF, U+1FB2, U+1FB4, U+1FB7, U+1FC2, U+1FC4, U+1FC7, U+1FF2, U+1FF4 and U+1FF7, the Greek letters with a ypogegrammeni, whose U+0345 folds to U+03B9 of class zero; what Apple's driver hashes for them is in no text (MU20)",
    "U4 the hash is the CRC-32C, with the initial value all ones and no final complement, of the normalised characters as 32-bit little-endian words, without the final null character, kept to its low 22 bits (apfsck `dentry_hash`); page 79 names a null-terminated UTF-32 string, and its two complements cancel",
];

/// The canonical combining class of `ch`.
pub fn combining_class(ch: u32) -> u8 {
    tables::CCC
        .binary_search_by_key(&ch, |(c, _)| *c)
        .map_or(0, |i| tables::CCC[i].1)
}

const HANGUL_S_BASE: u32 = 0xac00;
const HANGUL_L_BASE: u32 = 0x1100;
const HANGUL_V_BASE: u32 = 0x1161;
const HANGUL_T_BASE: u32 = 0x11a7;
const HANGUL_T_COUNT: u32 = 28;
const HANGUL_N_COUNT: u32 = 21 * HANGUL_T_COUNT;
const HANGUL_S_COUNT: u32 = 19 * HANGUL_N_COUNT;

/// Push the full canonical decomposition of `ch` (Unicode, section 3.12
/// for a Hangul syllable).
fn decompose(ch: u32, out: &mut Vec<u32>) {
    if (HANGUL_S_BASE..HANGUL_S_BASE + HANGUL_S_COUNT).contains(&ch) {
        let s = ch - HANGUL_S_BASE;
        out.push(HANGUL_L_BASE + s / HANGUL_N_COUNT);
        out.push(HANGUL_V_BASE + (s % HANGUL_N_COUNT) / HANGUL_T_COUNT);
        if !s.is_multiple_of(HANGUL_T_COUNT) {
            out.push(HANGUL_T_BASE + s % HANGUL_T_COUNT);
        }
        return;
    }
    match tables::DECOMPOSITION.binary_search_by_key(&ch, |(c, _)| *c) {
        Ok(i) => out.extend_from_slice(tables::DECOMPOSITION[i].1),
        Err(_) => out.push(ch),
    }
}

/// Push the full case folding of `ch`.
fn fold(ch: u32, out: &mut Vec<u32>) {
    match tables::FOLDING.binary_search_by_key(&ch, |(c, _)| *c) {
        Ok(i) => out.extend_from_slice(tables::FOLDING[i].1),
        Err(_) => out.push(ch),
    }
}

/// The characters of `name` as the hash takes them (U1): decomposed,
/// folded when `case_fold`, and each run of characters of a nonzero
/// combining class put in the order of their classes, a stable sort.
pub fn normalize(name: &str, case_fold: bool) -> Vec<u32> {
    let mut decomposed = Vec::with_capacity(name.len());
    for ch in name.chars() {
        decompose(u32::from(ch), &mut decomposed);
    }
    let mut out = if case_fold {
        let mut folded = Vec::with_capacity(decomposed.len());
        for ch in decomposed {
            fold(ch, &mut folded);
        }
        folded
    } else {
        decomposed
    };
    let mut i = 0;
    while i < out.len() {
        if combining_class(out[i]) == 0 {
            i += 1;
            continue;
        }
        let start = i;
        while i < out.len() && combining_class(out[i]) != 0 {
            i += 1;
        }
        out[start..i].sort_by_key(|ch| combining_class(*ch));
    }
    out
}

/// A character on which apfsprogs' normaliser does not end when it folds
/// (U3): the checker does not judge the hash of a name that holds one on a
/// case-insensitive volume, and the writer refuses such a name there.
pub fn fold_unsettled(ch: char) -> bool {
    matches!(
        u32::from(ch),
        0x1f80
            ..=0x1faf
                | 0x1fb2
                | 0x1fb4
                | 0x1fb7
                | 0x1fc2
                | 0x1fc4
                | 0x1fc7
                | 0x1ff2
                | 0x1ff4
                | 0x1ff7
    )
}

/// CRC-32C without its final complement, from `crc` (U4).
fn crc32c_raw(mut crc: u32, bytes: &[u8]) -> u32 {
    for b in bytes {
        crc ^= u32::from(*b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0x82f6_3b78
            } else {
                crc >> 1
            };
        }
    }
    crc
}

/// The 22-bit hash of a name (page 79, U1 to U4).
pub fn hash(name: &str, case_insensitive: bool) -> u32 {
    let mut crc = !0u32;
    for ch in normalize(name, case_insensitive) {
        crc = crc32c_raw(crc, &ch.to_le_bytes());
    }
    crc & 0x003f_ffff
}

#[cfg(test)]
mod tests;
