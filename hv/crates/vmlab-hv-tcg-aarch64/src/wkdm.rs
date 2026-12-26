//! The page compression of the Apple cores, `wkdmc` and `wkdmd` (phase
//! asahi A5d, card #3485), on a CPU model with `Extensions::WKDM`. This
//! module has the words and the form of the compressed data; the loop
//! (`exec`) makes the accesses.
//!
//! - **The words.** `0x00200800 | rD << 5 | rS` compresses the page at rS to
//!   rD, `0x00200c00 | rD << 5 | rS` expands the data at rS into the page at
//!   rD. The page is aligned to its size and the compressed data to 64
//!   bytes; the lower bits of both addresses are ignored. A result comes
//!   back in rS ([`Packed::status`]).
//! - **The method** is WKdm: a dictionary of 16 words, all zero at the
//!   start, and for each word of the page a tag of two bits. 0: the word is
//!   zero. 1: its upper 22 bits are those of a word of the dictionary. 2: it
//!   is new. 3: it is a word of the dictionary. The bits 10 to 17 of a word
//!   choose its place in the dictionary ([`PLACES`]). A new word and one of
//!   tag 1 go into the dictionary.
//! - **The form.** A header of three words, the ends of the last three parts
//!   counted in words from the start of the data. Then the tags, 256 words.
//!   Then the new words. Then the places of the tags 1 and 3, four bits
//!   each. Then the lower ten bits of the words of tag 1, three in a word.
//!   In a word of tags or of places the entry `i` is in the byte `i % 4`.
//!   Zeros fill the last block of 64 bytes.
//! - **The result in rS** ([`Packed::status`]). Bits 7 to 0: the size in
//!   blocks of 64 bytes, less one. Bit 8: every word of the page has one
//!   value, and there is no data. From bit 12 on: the code of an error.
//!
//! Sources read:
//! - W1: the Asahi page "Apple Proprietary Instructions": the words, the
//!   alignment, and that a result comes back in rS.
//! - X: the kernel sources that Apple publishes (XNU, `osfmk/arm64/
//!   WKdmCompress_16k.s`, `WKdmDecompress_16k.s`, `WKdmData.s`, read for
//!   the form of the data and the table of places, no code taken). They
//!   have the method in software for a page of 16 KiB.
//!
//! - TR: one boot of macOS 13.5 (card #3485, start 3) with a result that was
//!   the length in bytes. The kernel put the next page behind the last one,
//!   (bits 7 to 0, plus 1) times 64 bytes on, at once behind it when bit 8
//!   was set, and stopped with the code of the bits from 12 on.
//!
//! Marks: D (ours, no source). That bit 8 stands for a page of one value is
//! inferred from the kernel's published `vm_compressor.c`, where such a page
//! alone takes no space. That the instructions use the form of the software
//! is D, and so are the size of the page, the result of `wkdmd`, the number
//! of the code, and that both are undefined at EL0. A page that does not get
//! smaller says 256 blocks and has no data: the same source keeps a page
//! whose size is not below that of a page as it is. The software has a second
//! form for a page that is mostly zero. It is not here: `wkdmd` is given no
//! length, and that form does not say where it ends.

// The path is spelled out for the fuzz target, which compiles this file by
// its path, where a module's children are looked up beside the file.
#[path = "wkdm/fuzzing.rs"]
pub mod fuzzing;
#[cfg(test)]
mod tests;

/// The bit of `AIDR_EL1` that says that the CPU has the instructions (the
/// Asahi page "System Registers", m1n1's `AIDR_EL1_WKDM`).
pub const AIDR_WKDM: u64 = 1 << 1;

/// The size of the page (D).
pub const PAGE: usize = 0x4000;
/// The alignment of the compressed data.
pub const ALIGN: u64 = 64;

const WORDS: usize = PAGE / 4;
const HEADER: usize = 3;
/// The header and the tags, in words: where the new words start.
const FIXED: usize = HEADER + WORDS / 16;
/// The bytes that every compressed page has.
pub const FIXED_BYTES: usize = FIXED * 4;

/// The place in the dictionary for the bits 10 to 17 of a word.
#[rustfmt::skip]
const PLACES: [u8; 256] = [
    0, 13, 2, 14, 4, 3, 7, 5, 1, 9, 12, 6, 11, 10, 8, 15,
    2, 3, 7, 5, 1, 15, 4, 9, 6, 12, 11, 8, 13, 14, 10, 3,
    2, 12, 4, 13, 15, 7, 14, 8, 5, 6, 9, 10, 11, 1, 2, 10,
    15, 8, 5, 11, 1, 9, 13, 6, 4, 14, 12, 3, 7, 4, 2, 10,
    9, 7, 8, 3, 1, 11, 13, 5, 6, 12, 15, 14, 10, 12, 2, 8,
    7, 9, 1, 11, 5, 14, 15, 6, 13, 4, 3, 3, 1, 12, 5, 2,
    13, 4, 15, 6, 9, 11, 7, 14, 10, 8, 9, 5, 6, 15, 10, 11,
    13, 4, 8, 1, 12, 2, 7, 14, 3, 7, 8, 10, 13, 9, 4, 5,
    12, 2, 1, 15, 6, 14, 11, 3, 2, 9, 6, 7, 4, 15, 5, 14,
    8, 10, 12, 3, 1, 11, 13, 11, 10, 3, 14, 2, 9, 6, 15, 7,
    12, 1, 8, 5, 4, 13, 15, 3, 6, 9, 2, 1, 4, 14, 12, 11,
    10, 13, 8, 5, 7, 8, 3, 9, 7, 6, 14, 10, 4, 13, 11, 1,
    5, 15, 2, 12, 12, 13, 3, 5, 8, 11, 9, 7, 1, 10, 6, 2,
    14, 15, 4, 9, 8, 2, 10, 1, 13, 6, 11, 5, 3, 7, 12, 14,
    4, 15, 1, 13, 15, 12, 5, 4, 14, 11, 6, 2, 10, 3, 8, 7,
    9, 6, 8, 3, 1, 5, 4, 15, 9, 7, 2, 13, 10, 12, 11, 14,
];

fn place(word: u32) -> usize {
    PLACES[(word >> 10 & 0xff) as usize].into()
}

/// The two instructions, with the registers of the source and the
/// destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    Compress { from: u8, to: u8 },
    Expand { from: u8, to: u8 },
}

/// The instruction of `word`. `None`: another one.
#[inline]
pub fn form(word: u32) -> Option<Form> {
    let (from, to) = ((word & 31) as u8, (word >> 5 & 31) as u8);
    match word & !0x3ff {
        0x0020_0800 => Some(Form::Compress { from, to }),
        0x0020_0c00 => Some(Form::Expand { from, to }),
        _ => None,
    }
}

/// What became of a page or of its data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Packed {
    /// Data of so many bytes, whole blocks of [`ALIGN`].
    Data(usize),
    /// Every word of the page has the same value: no data.
    Value,
    /// The data would not be smaller than the page: no data.
    Full,
    /// The data is no compressed page.
    Wrong,
}

impl Packed {
    /// The bytes of the data.
    pub fn bytes(self) -> usize {
        match self {
            Self::Data(bytes) => bytes,
            _ => 0,
        }
    }

    /// What rS holds after the instruction (the module comment).
    pub fn status(self) -> u64 {
        match self {
            Self::Data(bytes) => (bytes as u64).div_ceil(ALIGN).saturating_sub(1) & 0xff,
            Self::Value => 1 << 8,
            Self::Full => 0xff,
            Self::Wrong => 1 << 12,
        }
    }
}

fn word_at(bytes: &[u8], index: usize) -> u32 {
    let at = index * 4;
    bytes
        .get(at..at + 4)
        .and_then(|word| word.try_into().ok())
        .map_or(0, u32::from_le_bytes)
}

fn put(bytes: &mut [u8], index: usize, word: u32) {
    let at = index * 4;
    if let Some(place) = bytes.get_mut(at..at + 4) {
        place.copy_from_slice(&word.to_le_bytes());
    }
}

/// Where the entry `index` of a part with `bits` bits an entry is: the word
/// of the part and the shift in it, for the tags and the places.
fn lane(index: usize, bits: usize) -> (usize, usize) {
    let entries = 32 / bits;
    let inside = index % entries;
    (index / entries, inside % 4 * 8 + inside / 4 * bits)
}

/// The words of a part with `count` entries, `each` to a word.
const fn words_of(count: usize, each: usize) -> usize {
    count.div_ceil(each)
}

/// Compress `page` into `out`, which holds nothing of use when there is no
/// data.
pub fn compress(page: &[u8; PAGE], out: &mut [u8; PAGE]) -> Packed {
    let value = word_at(page, 0);
    if (1..WORDS).all(|index| word_at(page, index) == value) {
        return Packed::Value;
    }
    let mut dictionary = [0u32; 16];
    let mut places = [0u8; WORDS];
    let mut lows = [0u16; WORDS];
    let (mut new, mut hits, mut partial) = (FIXED, 0, 0);
    let mut tags = [0u32; WORDS / 16];
    for index in 0..WORDS {
        let word = word_at(page, index);
        if word == 0 {
            continue;
        }
        let at = place(word);
        let old = std::mem::replace(&mut dictionary[at], word);
        let tag = if old == word {
            3
        } else if old >> 10 == word >> 10 {
            lows[partial] = (word & 0x3ff) as u16;
            partial += 1;
            1
        } else {
            put(out, new, word);
            new += 1;
            2
        };
        if tag != 2 {
            places[hits] = at as u8;
            hits += 1;
        }
        let (part, shift) = lane(index, 2);
        tags[part] |= tag << shift;
    }
    let places_end = new + words_of(hits, 8);
    let end = places_end + words_of(partial, 3);
    let bytes = (end * 4).next_multiple_of(ALIGN as usize);
    if bytes >= PAGE {
        return Packed::Full;
    }
    for (index, word) in [new, places_end, end].into_iter().enumerate() {
        put(out, index, word as u32);
    }
    for (index, word) in tags.into_iter().enumerate() {
        put(out, HEADER + index, word);
    }
    for (index, places) in places[..hits].chunks(8).enumerate() {
        let word = places.iter().enumerate().fold(0, |word, (entry, place)| {
            word | u32::from(*place) << lane(entry, 4).1
        });
        put(out, new + index, word);
    }
    for (index, lows) in lows[..partial].chunks(3).enumerate() {
        let word = (0..).zip(lows).fold(0, |word, (entry, low)| {
            word | u32::from(*low) << (entry * 10)
        });
        put(out, places_end + index, word);
    }
    out[end * 4..bytes].fill(0);
    Packed::Data(bytes)
}

/// The length in bytes that the header at the start of `data` gives. `None`:
/// it is the header of no compressed page.
pub fn length(data: &[u8]) -> Option<usize> {
    let [new, places, end] = [0, 1, 2].map(|index| word_at(data, index) as usize);
    let ordered = FIXED <= new && new <= places && places <= end;
    (ordered && end < WORDS).then_some(end * 4)
}

/// Expand the compressed page in `data` into `page`: its length in bytes.
/// `None`: it is no compressed page, and `page` holds nothing of use. A page
/// has a fixed number of words, so the time has a bound for any `data`.
pub fn expand(data: &[u8; PAGE], page: &mut [u8; PAGE]) -> Option<usize> {
    let length = length(data)?;
    let [new_end, places_end, end] = [0, 1, 2].map(|index| word_at(data, index) as usize);
    let mut dictionary = [0u32; 16];
    let (mut new, mut hits, mut partial) = (FIXED, 0, 0);
    for index in 0..WORDS {
        let (part, shift) = lane(index, 2);
        let tag = word_at(data, HEADER + part) >> shift & 3;
        let word = match tag {
            0 => 0,
            2 => {
                if new == new_end {
                    return None;
                }
                let word = word_at(data, new);
                new += 1;
                dictionary[place(word)] = word;
                word
            }
            _ => {
                let (part, shift) = lane(hits, 4);
                if new_end + part >= places_end {
                    return None;
                }
                hits += 1;
                let entry = &mut dictionary[(word_at(data, new_end + part) >> shift & 15) as usize];
                if tag == 1 {
                    if places_end + partial / 3 >= end {
                        return None;
                    }
                    let low = word_at(data, places_end + partial / 3) >> (partial % 3 * 10);
                    partial += 1;
                    *entry = *entry & !0x3ff | low & 0x3ff;
                }
                *entry
            }
        };
        put(page, index, word);
    }
    Some(length)
}
