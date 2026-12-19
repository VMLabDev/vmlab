//! The LZBITMAP decoder against streams of made-up bytes: one written out
//! by hand, which pins the format apart from the tests' encoder, and the
//! encoder's ([`super::testing`]).

use super::testing::{encode, encode_with};
use super::{CHUNK, decode};

fn bytes(seed: u32, len: usize) -> Vec<u8> {
    (0..len as u32)
        .map(|i| (i.wrapping_add(seed).wrapping_mul(2_654_435_761) >> 11) as u8)
        .collect()
}

/// Text with repeats at several distances, `len` bytes.
fn repeats(len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(len);
    let words: [&[u8]; 5] = [
        b"made-up ",
        b"bitmap!!",
        b"\0\0\0\0\0\0\0\0",
        b"a period of twenty-four.",
        b"x",
    ];
    let mut n = 7u32;
    while out.len() < len {
        n = n.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        let w = words[(n >> 16) as usize % words.len()];
        for _ in 0..1 + (n >> 8) % 9 {
            out.extend(w);
        }
        if n.is_multiple_of(5) {
            out.extend(bytes(n, 13));
        }
    }
    out.truncate(len);
    out
}

/// A stream written out by hand: one packed chunk of 16 bytes of output,
/// and the chunk that ends the stream. The first step takes its bitmap
/// (eight literals) from the second area, by the nibble 0; the second
/// takes entry 0 of the table (eight repeats) by the nibble 3, at the
/// period 8 a chunk starts with.
#[test]
fn a_stream_written_by_hand_decodes() {
    let mut s = b"ZBM\t".to_vec();
    // The chunk: 15 bytes of header, 8 literals, no period byte, one
    // bitmap byte, one byte of nibbles, 17 bytes of table: 42 bytes.
    s.extend([42, 0, 0]);
    s.extend([16, 0, 0]);
    s.extend([23, 0, 0]); // the periods: none
    s.extend([23, 0, 0]); // the bitmaps
    s.extend([24, 0, 0]); // the nibbles
    s.extend(b"ABCDEFGH");
    s.push(0xff);
    s.push(0x30);
    s.extend([0; 17]);
    // The end: a chunk of six bytes and no output.
    s.extend([6, 0, 0, 0, 0, 0]);
    assert_eq!(decode(&s, 16).unwrap(), b"ABCDEFGHABCDEFGH");

    // A limit below the output is refused, and so is a cut stream.
    assert!(decode(&s, 15).unwrap_err().contains("limit"));
    for cut in [3, 8, 30, s.len() - 6, s.len() - 1] {
        assert!(decode(&s[..cut], 16).is_err(), "cut at {cut}");
    }
    // Without its magic.
    let mut other = s.clone();
    other[3] = b'\n';
    assert!(decode(&other, 16).unwrap_err().contains("magic"));
    // A first step that repeats: nothing lies a period back.
    let mut early = s.clone();
    early[4 + 15 + 8] = 0xfe;
    assert!(decode(&early, 16).unwrap_err().contains("period"));
    // The nibble 15 as a selection.
    let mut none = s.clone();
    none[4 + 15 + 9] = 0x3f;
    assert!(decode(&none, 16).unwrap_err().contains("no bitmap"));
    // An area past the chunk.
    let mut far = s.clone();
    far[4 + 12] = 42;
    assert!(decode(&far, 16).unwrap_err().contains("area 2"));
}

/// A new period of one byte and of two, read from the first area: the
/// nibbles 1 and 2.
#[test]
fn a_new_period_is_read_from_the_first_area() {
    let mut s = b"ZBM\t".to_vec();
    // 24 bytes of output: eight literals, then eight repeats at the
    // period 4 (one byte), then eight at the period 8 written in two.
    let len = 15 + 8 + 3 + 3 + 2 + 17;
    s.extend([len as u8, 0, 0]);
    s.extend([24, 0, 0]);
    s.extend([23, 0, 0]);
    s.extend([26, 0, 0]);
    s.extend([29, 0, 0]);
    s.extend(b"abcdWXYZ");
    s.extend([4, 8, 0]);
    s.extend([0xff, 0x00, 0x00]);
    s.extend([0x10, 0x02]);
    s.extend([0; 17]);
    s.extend([6, 0, 0, 0, 0, 0]);
    assert_eq!(decode(&s, 24).unwrap(), b"abcdWXYZWXYZWXYZWXYZWXYZ");
}

/// The encoder's streams decode to their input: repeats and bytes with
/// none, sizes that end inside a step, several chunks whose repeats reach
/// into the chunk before, stored chunks among packed ones, and no data.
#[test]
fn the_encoders_streams_decode_to_their_input() {
    for (name, data) in [
        ("nothing", Vec::new()),
        ("one byte", vec![7]),
        ("zeros", vec![0; 5000]),
        ("bytes with no repeat", bytes(3, 4097)),
        ("repeats", repeats(20_011)),
        ("repeats over chunks", repeats(3 * CHUNK + 5)),
        ("a full chunk", repeats(CHUNK)),
    ] {
        let s = encode(&data);
        assert!(decode(&s, data.len()).unwrap() == data, "{name}");
        // A long run of one bitmap is written with a repeat count.
        if name == "zeros" {
            assert!(s.len() < 100, "{} bytes for 5000 zeros", s.len());
        }
        for (chunk, store) in [(64, 0), (1000, 3), (8, 2), (CHUNK, 1)] {
            let s = encode_with(&data, chunk, &[1, 8, 16, 24, 300], store);
            assert!(
                decode(&s, data.len()).unwrap() == data,
                "{name}, chunks of {chunk}, every {store}th stored"
            );
        }
        if !data.is_empty() {
            assert!(decode(&s, data.len() - 1).is_err(), "{name}: the limit");
        }
    }
}

/// A changed or cut stream is refused or decodes to other bytes, and
/// never panics: every byte of a stream changed, and every length.
#[test]
fn a_broken_stream_never_panics() {
    let data = repeats(700);
    let s = encode_with(&data, 256, &[1, 8, 24, 300], 4);
    for at in 0..s.len() {
        for flip in [0x01, 0x80, 0xff] {
            let mut broken = s.clone();
            broken[at] ^= flip;
            let _ = decode(&broken, 4096);
        }
        let _ = decode(&s[..at], 4096);
    }
}
