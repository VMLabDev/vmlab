//! A small LZBITMAP encoder for the tests (card MC12e): it makes streams
//! the decoder of [`super`] reads, from made-up bytes. It is written from
//! the same description as the decoder and uses every form the decoder
//! reads: stored and packed chunks, the three ways to select a bitmap, a
//! new period of one and of two bytes, table entries with and without a
//! period, and repeat counts.

use super::{CHUNK, MAGIC};

/// The table of every chunk the encoder makes: (bitmap, period bytes).
/// Entry 0 repeats eight bytes, entry 1 takes eight literals, entry 2
/// repeats eight bytes after a new period of one byte.
const TABLE: [(u8, u8); 12] = {
    let mut t = [(0u8, 0u8); 12];
    t[1] = (0xff, 0);
    t[2] = (0x00, 1);
    t
};

fn u24(n: usize) -> [u8; 3] {
    [n as u8, (n >> 8) as u8, (n >> 16) as u8]
}

fn table_bytes() -> [u8; 17] {
    let mut out = [0u8; 17];
    for (i, (bitmap, periods)) in TABLE.iter().enumerate() {
        let entry = u16::from(*bitmap) | u16::from(*periods) << 8;
        for bit in 0..10 {
            if entry & (1 << bit) != 0 {
                let at = 10 * i + bit;
                out[at / 8] |= 1 << (at % 8);
            }
        }
    }
    out
}

/// One packed chunk that decodes to `data` after `before`, the output of
/// the chunks before it. `periods` are the periods the encoder tries.
fn packed(data: &[u8], before: &[u8], periods: &[usize]) -> Vec<u8> {
    let mut all = before.to_vec();
    let start = all.len();
    all.extend(data);
    let (mut literals, mut area1, mut area2) = (Vec::new(), Vec::new(), Vec::new());
    let mut nibbles: Vec<u8> = Vec::new();
    let mut period = 8;
    // The selections: (nibble, left before the step), for the repeats.
    let mut steps: Vec<(u8, usize)> = Vec::new();
    for (g, group) in data.chunks(8).enumerate() {
        let at = start + 8 * g;
        let bitmap_for = |p: usize| -> u8 {
            group.iter().enumerate().fold(0, |m, (i, b)| {
                let same = at + i >= p && all[at + i - p] == *b;
                if same { m } else { m | 1 << i }
            })
        };
        // The period with the fewest literals; the current one wins a tie.
        let best = std::iter::once(period)
            .chain(periods.iter().copied())
            .filter(|p| *p > 0 && *p < 1 << 16)
            .min_by_key(|p| bitmap_for(*p).count_ones())
            .unwrap();
        let bitmap = bitmap_for(best);
        // The bits past a short last group read as set: they are not read.
        let full = bitmap | (0xffu16 << group.len()) as u8;
        let number = if best == period {
            match full {
                0x00 => 3,
                0xff if group.len() == 8 => 4,
                _ => {
                    area2.push(bitmap);
                    0
                }
            }
        } else if best < 256 && bitmap == 0 && group.len() == 8 {
            area1.push(best as u8);
            5
        } else if best < 256 {
            area1.push(best as u8);
            area2.push(bitmap);
            1
        } else {
            area1.extend((best as u16).to_le_bytes());
            area2.push(bitmap);
            2
        };
        period = best;
        for (i, b) in group.iter().enumerate() {
            if bitmap & (1 << i) != 0 {
                literals.push(*b);
            }
        }
        steps.push((number, data.len() - 8 * g));
    }
    // The nibbles: a run of four or more steps of the entries 0 and 1
    // becomes one selection and a repeat count.
    let mut i = 0;
    while i < steps.len() {
        let (number, left) = steps[i];
        let mut run = 1;
        while (number == 3 || number == 4) && i + run < steps.len() && steps[i + run].0 == number {
            run += 1;
        }
        nibbles.push(number);
        if run >= 4 && left > 8 {
            nibbles.push(0xf);
            let mut more = run - 4;
            while more >= 15 {
                nibbles.push(0xf);
                more -= 15;
            }
            nibbles.push(more as u8);
            i += run;
        } else {
            i += 1;
        }
    }
    let mut area3 = Vec::new();
    for pair in nibbles.chunks(2) {
        area3.push(pair[0] | pair.get(1).copied().unwrap_or(0) << 4);
    }
    let len = 15 + literals.len() + area1.len() + area2.len() + area3.len() + 17;
    // A packed chunk as long as the stored form reads as stored: store it.
    if len == data.len() + 6 {
        return stored(data);
    }
    let off1 = 15 + literals.len();
    let off2 = off1 + area1.len();
    let off3 = off2 + area2.len();
    let mut out = Vec::with_capacity(len);
    out.extend(u24(len));
    out.extend(u24(data.len()));
    out.extend(u24(off1));
    out.extend(u24(off2));
    out.extend(u24(off3));
    out.extend(literals);
    out.extend(area1);
    out.extend(area2);
    out.extend(area3);
    out.extend(table_bytes());
    out
}

/// A stored chunk of `data`.
fn stored(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 6);
    out.extend(u24(data.len() + 6));
    out.extend(u24(data.len()));
    out.extend(data);
    out
}

/// An LZBITMAP stream of `data` in chunks of `chunk` bytes of output, at
/// most [`CHUNK`]: every `store`th chunk stored, the others packed with
/// the periods `periods` tried.
pub fn encode_with(data: &[u8], chunk: usize, periods: &[usize], store: usize) -> Vec<u8> {
    assert!(chunk > 0 && chunk <= CHUNK);
    let mut out = MAGIC.to_vec();
    for (i, piece) in data.chunks(chunk).enumerate() {
        if store > 0 && i % store == store - 1 {
            out.extend(stored(piece));
        } else {
            out.extend(packed(piece, &data[..i * chunk], periods));
        }
    }
    out.extend(stored(&[]));
    out
}

/// An LZBITMAP stream of `data`: full chunks, packed.
pub fn encode(data: &[u8]) -> Vec<u8> {
    encode_with(data, CHUNK, &[1, 8, 16, 24, 300, 4096], 0)
}
