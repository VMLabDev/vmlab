//! The LZBITMAP decoder of the disk composer (phase macos-m1, card MC12e,
//! #2793; stop S13): the files of the dyld shared cache in the user's OS
//! cryptex are compressed files of decmpfs kind 14 (measured: every one of
//! them), whose chunks are LZBITMAP streams.
//!
//! A stream opens with the magic `ZBM\t` and is a run of chunks. Each
//! chunk opens with two 24-bit little-endian lengths: its own, the header
//! included, and that of its output, at most 32 KiB. The chunk whose
//! output length is zero ends the stream.
//!
//! - **A stored chunk** is six bytes longer than its output: the output
//!   follows the header.
//! - **A packed chunk** has three more 24-bit offsets in its header, from
//!   the chunk's start, to three areas; the literal bytes start after the
//!   header. Its output is made eight bytes at a time. Each step takes a
//!   **bitmap** of eight bits, the lowest first: a set bit takes the next
//!   literal byte, a clear bit repeats the byte one **period** back in the
//!   output, which may lie in the output of an earlier chunk. The period
//!   is 8 at the start of a chunk.
//! - **The third area** is a run of nibbles, the low one of a byte first.
//!   A nibble selects the bitmap of a step: 0, 1 or 2 take the next byte
//!   of the second area as the bitmap and first read a new period of that
//!   many bytes, little-endian, from the first area; 3 to 14 take one of
//!   the twelve bitmaps of the chunk's table, each with its own count of
//!   period bytes; 15 selects none. While more than eight bytes of output
//!   are left, a nibble of 15 after a selection opens a repeat count: 4,
//!   plus each following nibble, as long as the nibble before was 15.
//! - **The table** is the last 17 bytes of the chunk: twelve entries of
//!   ten bits, the lowest bit first, eight of the bitmap and two of the
//!   count of period bytes (0 to 2).
//!
//! The decoder refuses a stream by name where it leaves its bounds: a
//! chunk past the input, an area past its chunk, a period of zero or
//! before the start of the output, an output past the limit the caller
//! gives.
//!
//! Sources: `libzbitmap.c` of linux-apfs-rw (Ernesto A. Fernández,
//! Corellium; `GPL-2.0+ OR MIT`, read under the MIT terms): the layout of
//! the stream, the chunk header, the three areas, the table, the repeat
//! count. Read for facts, nothing copied: the code here is our own, and
//! its tests decode streams that a small encoder of the tests makes from
//! made-up bytes. Apple publishes no description of the format.

/// The magic of a stream.
pub const MAGIC: &[u8; 4] = b"ZBM\t";
/// The most bytes one chunk decodes to.
pub const CHUNK: usize = 0x8000;
/// The header of every chunk, and of a packed one.
const HEADER: usize = 6;
const PACKED_HEADER: usize = 15;
/// The table of a packed chunk: its bytes and its entries.
const TABLE_BYTES: usize = 17;
const TABLE_ENTRIES: usize = 12;
/// The first nibble that selects an entry of the table.
const TABLE_BASE: u8 = 3;
/// The nibble that selects no bitmap.
const NONE: u8 = 0xf;

fn u24(b: &[u8], at: usize) -> Option<usize> {
    let s = b.get(at..at + 3)?;
    Some(usize::from(s[0]) | usize::from(s[1]) << 8 | usize::from(s[2]) << 16)
}

/// The nibbles of the third area: the low nibble of a byte first.
struct Nibbles<'a> {
    bytes: &'a [u8],
    /// The count of nibbles read.
    at: usize,
}

impl Nibbles<'_> {
    fn next(&mut self) -> Result<u8, String> {
        let byte = self
            .bytes
            .get(self.at / 2)
            .ok_or("the nibbles of a chunk end before its output")?;
        let n = if self.at.is_multiple_of(2) {
            byte & 0xf
        } else {
            byte >> 4
        };
        self.at += 1;
        Ok(n)
    }
}

/// One packed chunk as it is decoded.
struct Packed<'a> {
    chunk: &'a [u8],
    /// The next literal, the next period byte and the next bitmap byte.
    literal: usize,
    periods: usize,
    bitmaps: usize,
    nibbles: Nibbles<'a>,
    table: [(u8, u8); TABLE_ENTRIES],
    period: usize,
    /// The bytes of the chunk's output that are still to come.
    left: usize,
}

impl Packed<'_> {
    /// One step: up to eight bytes of output by `bitmap`, after a new
    /// period of `period_bytes` bytes.
    fn step(&mut self, bitmap: u8, period_bytes: u8, out: &mut Vec<u8>) -> Result<(), String> {
        if period_bytes > 0 {
            let mut period = 0;
            for i in 0..usize::from(period_bytes) {
                let b = self
                    .chunk
                    .get(self.periods)
                    .ok_or("the periods of a chunk end before its output")?;
                period |= usize::from(*b) << (8 * i);
                self.periods += 1;
            }
            self.period = period;
        }
        if self.period == 0 {
            return Err("a period of zero".into());
        }
        for bit in 0..8 {
            if self.left == 0 {
                break;
            }
            let byte = if bitmap & (1 << bit) != 0 {
                let b = self
                    .chunk
                    .get(self.literal)
                    .ok_or("the literals of a chunk end before its output")?;
                self.literal += 1;
                *b
            } else {
                let at = out.len().checked_sub(self.period).ok_or_else(|| {
                    format!(
                        "a period of {} bytes after {} bytes of output",
                        self.period,
                        out.len()
                    )
                })?;
                out[at]
            };
            out.push(byte);
            self.left -= 1;
        }
        Ok(())
    }

    /// The steps of one selection: the nibble, its repeat count, and the
    /// steps.
    fn selection(&mut self, out: &mut Vec<u8>) -> Result<(), String> {
        let number = self.nibbles.next()?;
        // A repeat count is read only while more than one step is left:
        // the nibbles of the last steps are selections.
        let mut repeat = 1usize;
        if self.left > 8 {
            let mut n = self.nibbles.next()?;
            if n == NONE {
                repeat = 4;
                while n == NONE {
                    n = self.nibbles.next()?;
                    repeat += usize::from(n);
                }
            } else {
                self.nibbles.at -= 1;
            }
        }
        if number == NONE {
            return Err("a selection of no bitmap".into());
        }
        for _ in 0..repeat {
            if self.left == 0 {
                // A repeat count past the output: the open decoder stops
                // its steps at the output's end too.
                break;
            }
            let (bitmap, period_bytes) = if number >= TABLE_BASE {
                self.table[usize::from(number - TABLE_BASE)]
            } else {
                let b = self
                    .chunk
                    .get(self.bitmaps)
                    .ok_or("the bitmaps of a chunk end before its output")?;
                self.bitmaps += 1;
                (*b, number)
            };
            self.step(bitmap, period_bytes, out)?;
        }
        Ok(())
    }
}

/// The table of a packed chunk, from its last [`TABLE_BYTES`] bytes.
fn table(chunk: &[u8]) -> Result<[(u8, u8); TABLE_ENTRIES], String> {
    let bytes = chunk
        .len()
        .checked_sub(TABLE_BYTES)
        .map(|at| &chunk[at..])
        .ok_or("a packed chunk shorter than its table")?;
    let bits = |from: usize, count: usize| -> u8 {
        (0..count).fold(0, |v, i| {
            let at = from + i;
            v | ((bytes[at / 8] >> (at % 8)) & 1) << i
        })
    };
    let mut out = [(0, 0); TABLE_ENTRIES];
    for (i, entry) in out.iter_mut().enumerate() {
        *entry = (bits(10 * i, 8), bits(10 * i + 8, 2));
        if entry.1 > 2 {
            return Err(format!(
                "entry {i} of a chunk's table reads {} period bytes",
                entry.1
            ));
        }
    }
    Ok(out)
}

/// The output of the LZBITMAP stream `input`, at most `limit` bytes.
pub fn decode(input: &[u8], limit: usize) -> Result<Vec<u8>, String> {
    if input.get(..4) != Some(MAGIC) {
        return Err("an LZBITMAP stream without its magic".into());
    }
    let mut out = Vec::new();
    let mut at = 4;
    loop {
        let start = at;
        let refused = |why: String| format!("LZBITMAP chunk at byte {start}: {why}");
        let (Some(len), Some(want)) = (u24(input, at), u24(input, at + 3)) else {
            return Err(refused("the input ends inside its header".into()));
        };
        if len < HEADER || at + len > input.len() {
            return Err(refused(format!(
                "{len} bytes, and the input has {} left",
                input.len() - at
            )));
        }
        if want > CHUNK {
            return Err(refused(format!(
                "{want} bytes of output, more than a chunk's {CHUNK}"
            )));
        }
        if out.len() + want > limit {
            return Err(refused(format!(
                "its output passes the limit of {limit} bytes"
            )));
        }
        let chunk = &input[at..at + len];
        at += len;
        if want == 0 {
            return Ok(out);
        }
        if len == want + HEADER {
            out.extend(&chunk[HEADER..]);
            continue;
        }
        if len < PACKED_HEADER {
            return Err(refused(format!("a packed chunk of {len} bytes")));
        }
        let area = |i: usize| -> Result<usize, String> {
            u24(chunk, HEADER + 3 * i)
                .filter(|off| *off < len)
                .ok_or_else(|| refused(format!("area {i} lies past the chunk")))
        };
        let (periods, bitmaps, nibbles) = (area(0)?, area(1)?, area(2)?);
        let mut packed = Packed {
            chunk,
            literal: PACKED_HEADER,
            periods,
            bitmaps,
            nibbles: Nibbles {
                bytes: &chunk[nibbles..],
                at: 0,
            },
            table: table(chunk).map_err(refused)?,
            period: 8,
            left: want,
        };
        while packed.left > 0 {
            packed.selection(&mut out).map_err(refused)?;
        }
    }
}

#[path = "lzbitmap/testing.rs"]
pub mod testing;
#[cfg(test)]
#[path = "lzbitmap/tests.rs"]
mod tests;
