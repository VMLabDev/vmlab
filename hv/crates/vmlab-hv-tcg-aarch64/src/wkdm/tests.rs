//! The form of the compressed data, on made-up pages, with what a real M1
//! made of the same pages (`hv/scripts/asahi-wkdm.py`, card #3485).

use super::fuzzing::{one, page};
use super::*;

/// A page of the words that `word` gives.
fn of(word: impl Fn(u32) -> u32) -> Box<[u8; PAGE]> {
    let mut page = Box::new([0; PAGE]);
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

/// FNV-1a, for the bytes that the M1 wrote.
fn digest(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |sum, byte| {
        (sum ^ u64::from(*byte)).wrapping_mul(0x100_0000_01b3)
    })
}

/// Runs of 1 to 40 of a zero, of a new word and of a partial match, that
/// start at each entry of a group (`runs` of the script).
fn runs(lead: u32) -> Box<[u8; PAGE]> {
    let mut words: Vec<_> = (1..=lead).map(|n| n * 0x1111_1111).collect();
    for count in 1..=40 {
        let new = 0x2000_0000 + count * 0x1_0400;
        for word in [0, new, new + 1] {
            words.extend((0..count).map(|_| word));
        }
    }
    of(|index| words.get(index as usize).copied().unwrap_or(7))
}

/// So many new words, and then zeros.
fn new(count: u32) -> Box<[u8; PAGE]> {
    of(move |index| if index < count { (index + 1) << 18 } else { 0 })
}

/// The result in rS and the digest of the data for each page are those of a
/// real M1. The pages are ours, and so is the data.
#[test]
fn the_pages_of_the_measurement_give_what_the_m1_gave() {
    let first = 0xc01;
    let text = b"the quick brown fox jumps over the lazy dog, ";
    let mut letters = Box::new([0; PAGE]);
    for (byte, letter) in letters.iter_mut().zip(text.iter().cycle()) {
        *byte = *letter;
    }
    let only = |at| of(move |index| if index == at { first } else { 0 });
    let tags = of(|index| match index {
        0 | 1 => first,
        2 => first + 1,
        20 => first + 2,
        _ => 0,
    });
    let sparse = of(|index| match index % 64 {
        0 => 0x1000_0000 + index * 0x101,
        _ => 0,
    });
    let mixed = of(|index| match index % 5 {
        1 => 0x1234_5400 + index % 512,
        2 => 0xcafe_0000,
        3 => 7,
        _ => 0,
    });
    let places = of(|index| if index < 256 { (index + 1) << 10 } else { 0 });
    for (name, page, status, sum) in [
        ("zero", of(|_| 0), 0x100, 0x6ba1_0e10_86d4_08d5),
        (
            "value",
            of(|_| 0xdead_beef),
            0x1_8000_0000_0100,
            0x53ef_a54e_c6c2_2d03,
        ),
        (
            "small value",
            of(|_| 5),
            0x2000_0000_0100,
            0x899a_d86f_664b_e115,
        ),
        ("first word", only(0), 0x3_0000_0000, 0xfc07_4b3d_554a_1637),
        (
            "last word",
            only(4095),
            0x3_0000_0000,
            0xd6cc_da44_7b31_4d82,
        ),
        ("tags", tags, 0xd_0000_0000, 0x4ef2_cc22_d8ab_8dfb),
        (
            "low bits",
            of(|index| 0x4000_0000 + index % 1024),
            0x6000_0000_0080,
            0xc81b_612f_d525_a56f,
        ),
        ("sparse", sparse, 0x1c0_0000_0006, 0xd295_f947_396c_aa55),
        ("places", places, 0x401_0000_0011, 0x4a42_8c68_2a85_d05d),
        ("mixed", mixed, 0x54c8_0000_0033, 0xec40_96c4_ad29_3ca8),
        ("text", letters, 0xec14_0000_00f2, 0xff7f_8cfa_9b9b_9fe9),
        (
            "255 blocks",
            new(3837),
            0x57eb_0000_00fe,
            0x2ddb_b947_43a3_cc78,
        ),
        (
            "256 blocks",
            new(3854),
            0x5858_0000_00ff,
            0xad52_aa72_916c_d255,
        ),
        ("too many", new(3856), 0x30ff, 0xbf28_70f3_998b_9dc1),
        ("runs", runs(0), 0x4098_0000_0008, 0xeb84_9164_dab2_d13f),
        ("runs + 1", runs(1), 0x409d_0000_0008, 0x87b8_06bd_3064_0665),
        ("runs + 2", runs(2), 0x40a2_0000_0008, 0x81a2_e23f_ff00_2ac5),
        ("runs + 3", runs(3), 0x40af_0000_0008, 0xbfde_90f7_7640_bc69),
    ] {
        let mut data = [0xee; PAGE];
        let packed = compress(&page, &mut data);
        assert_eq!(packed.status, status, "{name}");
        assert_eq!(packed.bytes as u64, ((status & 0xff) + 1) * 64, "{name}");
        assert_eq!(digest(&data[..packed.bytes]), sum, "{name}");
        // Nothing after the data is written.
        assert!(data[packed.bytes..].iter().all(|byte| *byte == 0xee));
        if status != FULL {
            let mut back = [0x5a; PAGE];
            let ones = Expanded::Done(status >> 32 << 32);
            assert_eq!(expand(&data[..packed.bytes], &mut back), ones, "{name}");
            assert!(back == *page, "{name} comes back");
        }
    }
}

/// An entry by hand: the tag, the value and its bits.
type Entry = (u32, u32, u32);
const ZERO: Entry = (0, 0, 0);
const fn literal(word: u32) -> Entry {
    (1, word, 32)
}
const fn same(place: u32) -> Entry {
    (2, place, 4)
}
const fn near(low: u32, place: u32) -> Entry {
    (3, low << 1 | place << 10, 14)
}
const fn run(count: u32) -> Entry {
    (3, 1 | count << 2, 14)
}

/// Data of these entries, and zeros behind them.
fn stream(entries: &[Entry]) -> [u8; PAGE] {
    let mut out = [0; PAGE];
    let mut writer = Writer {
        out: &mut out,
        words: 0,
        bits: 0,
        count: 0,
        group: [ZERO; 4],
        entries: 0,
    };
    for (tag, value, count) in entries {
        // What does not fit is cut off.
        if writer.entry(*tag, *value, *count).is_none() {
            return out;
        }
    }
    writer.end();
    out
}

/// Data by hand, and what a real M1 made of it (`streams` of the script).
#[test]
fn data_by_hand_gives_what_the_m1_gave() {
    let word = 0xdead_beef;
    let wrong = |name: &str, entries: &[Entry]| {
        let mut page = [0xee; PAGE];
        let done = expand(&stream(entries), &mut page);
        assert_eq!(done, Expanded::Done(WRONG), "{name}");
        assert_eq!(page, [0; PAGE], "{name}");
    };
    wrong("a run first", &[run(4095), ZERO]);
    wrong("a run after a new word", &[literal(word), run(4095)]);
    wrong(
        "a run after a partial match",
        &[literal(0xc01), near(5, 3), run(4094)],
    );
    wrong("a run after a run", &[ZERO, run(5), run(4090)]);
    wrong("an empty place", &[same(4)]);
    wrong("a partial match at an empty place", &[near(7, 4)]);
    wrong("another place", &[literal(0), same(1)]);
    // 4096 new words need more bytes than a page has.
    let all: Vec<_> = (1..=4096u32)
        .map(|n| literal(n.wrapping_mul(0x9e37_79b1)))
        .collect();
    wrong("new words only", &all);

    let right = |name: &str, entries: &[Entry], status: u64, start: &[u32]| {
        let mut page = [0xee; PAGE];
        assert_eq!(
            expand(&stream(entries), &mut page),
            Expanded::Done(status),
            "{name}"
        );
        let start = of(|index| start.get(index as usize).copied().unwrap_or(0));
        assert!(page == *start, "{name}");
    };
    right(
        "a run past the end",
        &[ZERO, ZERO, ZERO, ZERO, ZERO, run(4095)],
        0,
        &[],
    );
    right(
        "tags after the end",
        &[ZERO, run(4095), literal(word), literal(word)],
        0,
        &[],
    );
    // A partial match goes into its place.
    let start = [0xc01, 0xc05, 0xc05];
    right(
        "a place",
        &[literal(0xc01), near(5, 3), same(3)],
        0xb_0000_0000,
        &start,
    );
    right("a new zero", &[literal(0), same(0)], 0, &[]);
}

#[test]
fn data_that_ends_early_asks_for_more() {
    let mut data = [0; PAGE];
    let count = compress(&page(), &mut data).bytes;
    let mut out = [0; PAGE];
    for part in [0, 1, 64, 0x1000, count - 65] {
        assert_eq!(expand(&data[..part], &mut out), Expanded::Short, "{part}");
    }
    // It goes on where it stopped, wherever that is in a group.
    let mut parts = Expander::default();
    out.fill(0xee);
    for part in (0..count - 64).step_by(7) {
        assert_eq!(parts.go_on(&data[..part], &mut out), Expanded::Short);
    }
    assert_eq!(
        parts.go_on(&data[..count], &mut out),
        expand(&data, &mut [0; PAGE])
    );
    assert!(out == page());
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
