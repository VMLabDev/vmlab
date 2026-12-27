//! The page compression of the Apple cores, `wkdmc` and `wkdmd` (phase
//! asahi A5d, card #3485), on a CPU model with `Extensions::WKDM`. This
//! module has the words and the form of the compressed data; the loop
//! (`exec`) makes the accesses.
//!
//! - **The words.** `0x00200800 | rD << 5 | rS` compresses the page at rS to
//!   rD, `0x00200c00 | rD << 5 | rS` expands the data at rS into the page at
//!   rD. The page is aligned to its size and the compressed data to 64
//!   bytes; the lower bits of both addresses are ignored. A result comes
//!   back in rS.
//! - **The data** is a stream of bits, the lowest bit of a byte first, with
//!   zeros to the end of its last 64 bytes. Four entries make a group: their
//!   four tags of two bits, and then the value of each. An entry past the
//!   end of the page has the tag 0.
//!
//!   | Tag | Value | The entry |
//!   |---|---|---|
//!   | 0 | none | a word of zero |
//!   | 1 | 32 bits | a new word, which goes into its place of the dictionary |
//!   | 2 | 4 bits | the word at that place of the dictionary |
//!   | 3 | 0, 9 bits, 4 bits | the word at that place with other lower 9 bits, which goes into the place |
//!   | 3 | 1, 0, 12 bits | so many more of the word of the entry before, which has the tag 0 or 2 |
//!
//! - **The dictionary** has 16 places, all empty at the start ([`place`]).
//! - **A run** is written for 8 or more words after a zero, and for 3 or
//!   more after an entry of tag 2.
//! - **The result of `wkdmc`.** Bits 7 to 0: the size in blocks of 64 bytes,
//!   less one. Bit 8: every word of the page has one value. From bit 32 on:
//!   how many bits of the page are one. [`FULL`]: the data would be longer
//!   than the page, and is the page itself.
//! - **The result of `wkdmd`.** From bit 32 on: how many bits of the page are
//!   one. [`WRONG`]: the data is no compressed page, and the page is zero.
//!
//! Sources:
//! - W1: the Asahi page "Apple Proprietary Instructions": the words, the
//!   alignment, and that a result comes back in rS.
//! - M: a real M1, measured with pages and data of our own under m1n1
//!   (`hv/scripts/asahi-wkdm.py`, card #3485): all of the above. The tests
//!   hold its results.
//!
//! Marks: D (ours, not measured). An entry of tag 3 that starts with the bits
//! 1 and 1 is a run too: the M1 took one of them so. A run of no words is
//! wrong. How far `wkdmd` reads: here up to the page of 4 KiB in which the
//! data ends. That both are undefined below EL2: the M1 took an exception
//! there under m1n1, and its class was not read.

// The path is spelled out for the fuzz target, which compiles this file by
// its path, where a module's children are looked up beside the file.
#[path = "wkdm/fuzzing.rs"]
pub mod fuzzing;
#[cfg(test)]
mod tests;

/// The bit of `AIDR_EL1` that says that the CPU has the instructions (the
/// Asahi page "System Registers", m1n1's `AIDR_EL1_WKDM`).
pub const AIDR_WKDM: u64 = 1 << 1;

/// The size of the page.
pub const PAGE: usize = 0x4000;
/// The alignment of the compressed data.
pub const ALIGN: u64 = 64;
/// The result of `wkdmc` for a page that does not get smaller.
pub const FULL: u64 = 0x30ff;
/// The result of `wkdmd` for data that is no compressed page.
pub const WRONG: u64 = 0x2000;

const WORDS: usize = PAGE / 4;
/// The bits of a word that a partial match brings along.
const LOW: u32 = 0x1ff;

/// The place of a word in the dictionary.
fn place(word: u32) -> usize {
    ((word >> 10 ^ word >> 14) & 15) as usize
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

/// What `compress` gives: the bytes of the data, and the result in rS.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Compressed {
    pub bytes: usize,
    pub status: u64,
}

/// What became of compressed data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expanded {
    /// It ended, with this result in rS ([`WRONG`] too).
    Done(u64),
    /// The data goes on behind the bytes that were given.
    Short,
}

fn word_at(bytes: &[u8; PAGE], index: usize) -> u32 {
    let at = index * 4;
    bytes
        .get(at..at + 4)
        .and_then(|word| word.try_into().ok())
        .map_or(0, u32::from_le_bytes)
}

fn put(bytes: &mut [u8; PAGE], index: usize, word: u32) -> Option<()> {
    let at = index * 4;
    bytes
        .get_mut(at..at + 4)?
        .copy_from_slice(&word.to_le_bytes());
    Some(())
}

/// The stream of `wkdmc`, in a page. `None`: the page is full.
struct Writer<'a> {
    out: &'a mut [u8; PAGE],
    /// The words that are written, and the bits that are not yet.
    words: usize,
    bits: u64,
    count: u32,
    /// The entries of the group that is open: tags, and values with their
    /// bits.
    group: [(u32, u32, u32); 4],
    entries: usize,
}

impl Writer<'_> {
    fn bits(&mut self, value: u32, count: u32) -> Option<()> {
        self.bits |= u64::from(value) << self.count;
        self.count += count;
        if self.count >= 32 {
            put(self.out, self.words, self.bits as u32)?;
            self.words += 1;
            self.bits >>= 32;
            self.count -= 32;
        }
        Some(())
    }

    fn close(&mut self) -> Option<()> {
        let group = std::mem::take(&mut self.group);
        self.entries = 0;
        let tags = (0..)
            .zip(group)
            .fold(0, |all, (n, (tag, ..))| all | tag << (2 * n));
        self.bits(tags, 8)?;
        group
            .into_iter()
            .try_for_each(|(_, value, count)| self.bits(value, count))
    }

    fn entry(&mut self, tag: u32, value: u32, count: u32) -> Option<()> {
        self.group[self.entries] = (tag, value, count);
        self.entries += 1;
        if self.entries == 4 {
            self.close()
        } else {
            Some(())
        }
    }

    /// Close the stream: its bytes, whole blocks of [`ALIGN`].
    fn end(mut self) -> Option<usize> {
        if self.entries != 0 {
            self.close()?;
        }
        if self.count != 0 {
            self.bits(0, 32 - self.count)?;
        }
        let used = self.words * 4;
        let bytes = used.next_multiple_of(ALIGN as usize);
        self.out[used..bytes].fill(0);
        Some(bytes)
    }
}

fn pack(page: &[u8; PAGE], out: &mut [u8; PAGE]) -> Option<usize> {
    let mut dictionary = [None; 16];
    let mut writer = Writer {
        out,
        words: 0,
        bits: 0,
        count: 0,
        group: [(0, 0, 0); 4],
        entries: 0,
    };
    let mut index = 0;
    while index < WORDS {
        let word = word_at(page, index);
        index += 1;
        let at = place(word);
        let least = match dictionary[at] {
            _ if word == 0 => {
                writer.entry(0, 0, 0)?;
                8
            }
            Some(old) if old == word => {
                writer.entry(2, at as u32, 4)?;
                3
            }
            Some(old) if old & !LOW == word & !LOW => {
                writer.entry(3, (word & LOW) << 1 | (at as u32) << 10, 14)?;
                dictionary[at] = Some(word);
                continue;
            }
            _ => {
                writer.entry(1, word, 32)?;
                dictionary[at] = Some(word);
                continue;
            }
        };
        let run = (index..WORDS)
            .take_while(|next| word_at(page, *next) == word)
            .count();
        if run >= least {
            writer.entry(3, 1 | (run as u32) << 2, 14)?;
            index += run;
        }
    }
    writer.end()
}

/// Compress `page` into `out`.
pub fn compress(page: &[u8; PAGE], out: &mut [u8; PAGE]) -> Compressed {
    let Some(bytes) = pack(page, out) else {
        *out = *page;
        return Compressed {
            bytes: PAGE,
            status: FULL,
        };
    };
    let first = word_at(page, 0);
    let value = (1..WORDS).all(|index| word_at(page, index) == first);
    Compressed {
        bytes,
        status: (bytes as u64 / ALIGN - 1) | (u64::from(value) << 8) | ones(page),
    }
}

/// How many bits of the page are one, where a result has the number.
fn ones(page: &[u8; PAGE]) -> u64 {
    (0..WORDS)
        .map(|index| u64::from(word_at(page, index).count_ones()))
        .sum::<u64>()
        << 32
}

/// The stream of `wkdmd`.
struct Reader<'a> {
    data: &'a [u8],
    /// The bit that comes next.
    at: usize,
}

impl Reader<'_> {
    /// The next `count` bits, at most 32. `None`: the data ends before.
    fn bits(&mut self, count: usize) -> Option<u32> {
        let (byte, shift) = (self.at / 8, self.at % 8);
        let bytes = if let Some(bytes) = self.data.get(byte..byte + 8) {
            bytes.try_into().ok()?
        } else {
            let end = (self.at + count).div_ceil(8);
            let mut bytes = [0; 8];
            bytes[..end - byte].copy_from_slice(self.data.get(byte..end)?);
            bytes
        };
        self.at += count;
        Some((u64::from_le_bytes(bytes) >> shift & ((1 << count) - 1)) as u32)
    }
}

/// How far `wkdmd` is in its data, at the start of a group.
#[derive(Clone, Default)]
pub struct Expander {
    at: usize,
    index: usize,
    dictionary: [Option<u32>; 16],
    /// The word that a run can repeat.
    last: Option<u32>,
}

/// The most bytes that a group touches: 136 bits, and a part of a byte.
const GROUP: usize = 18;

impl Expander {
    /// Go on in `data`, the first bytes of a compressed page, which is the
    /// data of the call before and more. Data that needs more than [`PAGE`]
    /// bytes is wrong. Every group gives a word or is wrong, so the time has
    /// a bound for any `data`.
    pub fn go_on(&mut self, data: &[u8], page: &mut [u8; PAGE]) -> Expanded {
        let data = &data[..data.len().min(PAGE)];
        while self.index < WORDS {
            // Near the end of the data a group can be cut off, and starts
            // again with more of it.
            let before = (self.at / 8 + GROUP > data.len()).then(|| self.clone());
            match self.group(data, page) {
                Some(true) => {}
                None if data.len() < PAGE => {
                    if let Some(before) = before {
                        *self = before;
                    }
                    return Expanded::Short;
                }
                _ => {
                    page.fill(0);
                    return Expanded::Done(WRONG);
                }
            }
        }
        Expanded::Done(ones(page))
    }

    /// The next group. `None`: the data ends in it. Not true: it is wrong.
    fn group(&mut self, data: &[u8], page: &mut [u8; PAGE]) -> Option<bool> {
        let mut reader = Reader { data, at: self.at };
        let tags = reader.bits(8)?;
        for entry in 0..4 {
            if self.index == WORDS {
                break;
            }
            let word = match tags >> (2 * entry) & 3 {
                0 => {
                    self.last = Some(0);
                    0
                }
                1 => {
                    let word = reader.bits(32)?;
                    self.dictionary[place(word)] = Some(word);
                    self.last = None;
                    word
                }
                2 => {
                    self.last = self.dictionary[reader.bits(4)? as usize];
                    let Some(word) = self.last else {
                        return Some(false);
                    };
                    word
                }
                _ => {
                    let value = reader.bits(14)?;
                    if value & 1 != 0 {
                        let run = value as usize >> 2;
                        let Some(word) = self.last.take().filter(|_| run != 0) else {
                            return Some(false);
                        };
                        // A run that is too long ends with the page.
                        let end = WORDS.min(self.index + run);
                        for at in self.index..end {
                            put(page, at, word);
                        }
                        self.index = end;
                        continue;
                    }
                    self.last = None;
                    let old = &mut self.dictionary[value as usize >> 10];
                    let Some(word) = old else {
                        return Some(false);
                    };
                    *word = *word & !LOW | value >> 1 & LOW;
                    *word
                }
            };
            put(page, self.index, word);
            self.index += 1;
        }
        self.at = reader.at;
        Some(true)
    }
}

/// Expand `data`, the first bytes of a compressed page, into `page`.
pub fn expand(data: &[u8], page: &mut [u8; PAGE]) -> Expanded {
    Expander::default().go_on(data, page)
}
