//! The form of the compressed data, on made-up pages.

use super::fuzzing::{one, page};
use super::*;

/// A page of the words that `word` gives.
fn of(word: impl Fn(u32) -> u32) -> [u8; PAGE] {
    let mut page = [0; PAGE];
    for (index, bytes) in page.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        *bytes = word(index as u32).to_le_bytes();
    }
    page
}

/// A small generator (xorshift), so that a run repeats.
fn random(seed: u64) -> impl FnMut() -> u64 {
    let mut state = seed | 1;
    move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    }
}

/// Compress and expand: the bytes that the header gives. `None`: no data.
fn round_trip(page: &[u8; PAGE]) -> Option<usize> {
    let mut data = [0xee; PAGE];
    let Packed::Data(packed) = compress(page, &mut data) else {
        return None;
    };
    let used = length(&data).expect("a header");
    assert_eq!(packed, used.next_multiple_of(64));
    assert!(data[used..packed].iter().all(|byte| *byte == 0));
    // Bytes after the data change nothing.
    data[packed..].fill(0x77);
    let mut back = [0x5a; PAGE];
    assert_eq!(expand(&data, &mut back), Some(used));
    assert!(back == *page, "the page comes back");
    Some(used)
}

/// The bits that the kernel of macOS 13.5 took from a result (card #3485).
#[test]
fn the_result_has_the_blocks_the_mark_and_the_code() {
    for (bytes, status) in [(64, 0), (1088, 16), (PAGE - 64, 254)] {
        assert_eq!(Packed::Data(bytes).status(), status);
    }
    // A length that ends inside a block counts the whole block.
    assert_eq!(Packed::Data(1036).status(), 16);
    assert_eq!(Packed::Value.status(), 0x100);
    assert_eq!((Packed::Full.status() + 1) * 64, PAGE as u64);
    assert_eq!(Packed::Wrong.status() >> 12, 1);
}

#[test]
fn a_page_of_one_value_has_no_data() {
    for value in [0, 5, 0xdead_beef] {
        assert_eq!(compress(&of(|_| value), &mut [0; PAGE]), Packed::Value);
        let but_one = of(|index| value ^ u32::from(index == 4095));
        assert!(round_trip(&but_one).is_some());
    }
}

#[test]
fn the_words_name_the_registers() {
    // The word that a kernel ran: x0 is the page, x1 the data.
    let compress = Form::Compress { from: 0, to: 1 };
    assert_eq!(form(0x0020_0820), Some(compress));
    let expand = Form::Expand { from: 31, to: 2 };
    assert_eq!(form(0x0020_0c5f), Some(expand));
    for other in [0x0020_07ff, 0x0020_1000, 0x0020_1400, 0x8020_0820, 0] {
        assert_eq!(form(other), None);
    }
}

#[test]
fn made_up_pages_come_back_with_the_length_of_the_method() {
    // One value but for a zero: one new word and 4094 places.
    let but_one = |value| of(move |index| if index == 9 { 0 } else { value });
    assert_eq!(
        round_trip(&but_one(0xdead_beef)),
        Some(FIXED_BYTES + 4 + 2048)
    );
    // A value below 1024 is in the zero of the dictionary at the start: one
    // word of lower bits, and a place for every other word.
    assert_eq!(round_trip(&but_one(5)), Some(FIXED_BYTES + 2048 + 4));
    // Words that differ in their lower bits alone: 4096 of those, three to a
    // word, less the first, which is new.
    assert_eq!(
        round_trip(&of(|index| 0x4000_0000 + index % 1024)),
        Some(FIXED_BYTES + 4 + 2048 + 1365 * 4)
    );
    let mut text = [0; PAGE];
    let words = b"the quick brown fox jumps over the lazy dog, ";
    for (byte, letter) in text.iter_mut().zip(words.iter().cycle()) {
        *byte = *letter;
    }
    // Letters differ in their upper bits too: nearly every word is new.
    assert_eq!(round_trip(&text), None);
    assert!(round_trip(&page()).is_some());
}

#[test]
fn a_page_that_does_not_get_smaller_is_refused_at_the_border() {
    let mut next = random(3485);
    let mut noise = [0; PAGE];
    for bytes in noise.as_chunks_mut::<8>().0 {
        *bytes = next().to_le_bytes();
    }
    assert_eq!(round_trip(&noise), None);
    // New words only, then zeros: 3821 of them end with the last block but
    // one of a page, and one more does not fit.
    let new = |count: u32| of(move |index| if index < count { (index + 1) << 18 } else { 0 });
    assert_eq!(round_trip(&new(3821)), Some(PAGE - 64));
    assert_eq!(compress(&new(3822), &mut [0; PAGE]), Packed::Full);
}

/// The bits of a small page, worked out by hand from the description.
#[test]
fn the_parts_are_where_the_form_puts_them() {
    let first = 0x0000_0c01; // The bits 10 to 17 are 3: the place 14.
    let page = of(|index| match index {
        0 => first,
        1 => first,
        2 => first + 1,
        20 => first + 2,
        _ => 0,
    });
    let mut data = [0; PAGE];
    assert_eq!(compress(&page, &mut data), Packed::Data(1088));
    assert_eq!(length(&data), Some(FIXED_BYTES + 12));
    let end = FIXED as u32;
    assert_eq!(
        [0, 1, 2].map(|at| word_at(&data, at)),
        [end + 1, end + 2, end + 3]
    );
    // The tags 2, 3, 1 in the bytes 0 to 2, and the entry 20 (4 of the
    // second word) in the bits 2 and 3 of its byte 0.
    assert_eq!(word_at(&data, 3), 0x0001_0302);
    assert_eq!(word_at(&data, 4), 1 << 2);
    assert_eq!(word_at(&data, FIXED), first);
    assert_eq!(word_at(&data, FIXED + 1), 0x000e_0e0e);
    assert_eq!(word_at(&data, FIXED + 2), 2 | 3 << 10);
}

#[test]
fn wrong_data_is_refused() {
    let mut good = [0; PAGE];
    assert!(matches!(compress(&page(), &mut good), Packed::Data(_)));
    let end = word_at(&good, 2);
    let [new, places] = [0, 1].map(|at| word_at(&good, at));
    let refused = |changes: &[(usize, u32)]| {
        let mut data = good;
        for (at, word) in changes {
            put(&mut data, *at, *word);
        }
        assert_eq!(expand(&data, &mut [0; PAGE]), None, "{changes:x?}");
    };
    // The header: a part that ends before it starts, or outside the page.
    refused(&[(0, FIXED as u32 - 1)]);
    refused(&[(0, places + 1)]);
    refused(&[(1, end + 1)]);
    for outside in [WORDS as u32, 1 << 30, u32::MAX] {
        refused(&[(2, outside)]);
    }
    refused(&[(0, 0), (1, 0), (2, 0)]);
    // Tags that need more than their part has.
    refused(&[(0, new - 1)]);
    refused(&[(1, new)]);
    refused(&[(2, places)]);
    for tags in [0x5555_5555, 0xaaaa_aaaa, u32::MAX] {
        let all: Vec<_> = (HEADER..FIXED).map(|at| (at, tags)).collect();
        refused(&all);
    }
    assert_eq!(expand(&[0; PAGE], &mut [0; PAGE]), None);
    assert_eq!(expand(&[0xff; PAGE], &mut [0; PAGE]), None);
}

#[test]
fn the_fuzz_body_takes_any_input() {
    let mut next = random(17);
    for round in 0..600u32 {
        let count = next() as usize % if round % 8 == 0 { PAGE + 2 } else { 200 };
        let mut input = vec![(round % 3) as u8];
        // Small values too, which reach the later checks.
        let mask = [0xff, 3, 0x11][next() as usize % 3];
        input.extend((0..count).map(|_| next() as u8 & mask));
        one(&input);
    }
    one(&[]);
}
