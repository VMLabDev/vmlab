//! The name hash against apfsprogs' normaliser (MQ13), measured on helios
//! by card MC12c-w1 with a harness around apfsprogs b9c4cb4 `lib/unicode.c`
//! that is not in the repo.

use super::{fold_unsettled, hash, normalize};

/// FNV-1a over the hash of each one-character name, below U+100000 and
/// without the surrogates, as four little-endian bytes each; on a
/// case-insensitive volume without the characters of U3.
fn digest(case_insensitive: bool) -> u64 {
    let mut fnv = 0xcbf2_9ce4_8422_2325u64;
    for ch in (1..0x10_0000u32).filter_map(char::from_u32) {
        if case_insensitive && fold_unsettled(ch) {
            continue;
        }
        for b in hash(ch.encode_utf8(&mut [0; 4]), case_insensitive).to_le_bytes() {
            fnv ^= u64::from(b);
            fnv = fnv.wrapping_mul(0x0100_0000_01b3);
        }
    }
    fnv
}

#[test]
fn the_normaliser_agrees_with_apfsprogs() {
    // The same digest of apfsprogs' normaliser, measured on helios.
    assert_eq!(digest(false), 0xd8b8_2044_a61c_fe32);
    assert_eq!(digest(true), 0x9ee8_37d6_70a7_fecb);
}

#[test]
fn names_hash_as_apfsprogs_hashes_them() {
    // (name, case-sensitive, case-insensitive), each measured with
    // apfsprogs on helios.
    let cases: &[(&str, u32, u32)] = &[
        ("hello.txt", 0x3896e4, 0x3896e4),
        ("caf\u{e9}", 0x2868e1, 0x2868e1),
        ("cafe\u{301}", 0x2868e1, 0x2868e1),
        ("CAF\u{c9}", 0x202da6, 0x2868e1),
        ("\u{df}", 0x3e48f1, 0x201e6b),
        ("ss", 0x201e6b, 0x201e6b),
        ("a\u{323}\u{301}", 0x30b39b, 0x30b39b),
        ("a\u{301}\u{323}", 0x30b39b, 0x30b39b),
        ("\u{1ea1}\u{301}", 0x30b39b, 0x30b39b),
        ("\u{d55c}\u{ae00}", 0x3b2f9b, 0x3b2f9b),
        ("\u{130}", 0x3e8703, 0x3ee29a),
        ("Dir\u{308}ectory", 0x1abe77, 0x08589c),
        ("\u{1d11e}", 0x3ef488, 0x3ef488),
    ];
    for (name, sensitive, insensitive) in cases {
        assert_eq!(hash(name, false), *sensitive, "{name:?}");
        assert_eq!(hash(name, true), *insensitive, "{name:?} folded");
    }
    let long = "x".repeat(254);
    assert_eq!(hash(&long, false), 0x36de8a);
}

#[test]
fn marks_are_put_in_the_order_of_their_classes() {
    // U+0323 is of class 220, U+0301 of 230.
    assert_eq!(
        normalize("a\u{301}\u{323}", false),
        vec![0x61, 0x323, 0x301]
    );
    // A starter between them ends the run.
    assert_eq!(
        normalize("\u{301}b\u{323}", false),
        vec![0x301, 0x62, 0x323]
    );
    // Folding changes U+0345 (class 240) into U+03B9 (class 0).
    assert_eq!(
        normalize("\u{1f80}", true),
        vec![0x3b1, 0x313, 0x3b9]
    );
    assert!(fold_unsettled('\u{1f80}') && !fold_unsettled('a'));
}
