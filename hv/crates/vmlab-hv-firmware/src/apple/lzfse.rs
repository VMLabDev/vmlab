//! The LZFSE decoder of the boot stage for a kernel collection (phase
//! macos-m1, L2b, card MC3): the payload of the kernel file is an LZFSE
//! stream, and the boot stage unpacks it at boot (RA1: the file stays as
//! the user's restore image holds it).
//!
//! A stream is a run of blocks, each opened by a four-byte magic, and closed
//! by `bvx$`:
//!
//! - `bvx-`: raw bytes, after their count.
//! - `bvxn`: an LZVN block: the counts of its output and its input, then
//!   byte-aligned opcodes, each a literal of up to 271 bytes, a match, or
//!   both, ended by the opcode 6 and seven bytes.
//! - `bvx1` and `bvx2`: an LZFSE block: its literals in four interleaved FSE
//!   streams, and the (L, M, D) triples of its matches in three more, all
//!   read backwards from the end of their payload. `bvx1` carries its
//!   header and its frequency tables as plain words, `bvx2` packs the
//!   counts into three words and the tables into a prefix code.
//!
//! A match may reach back into the output of an earlier block. A distance
//! of 0 in an LZFSE triple, and an LZVN opcode without one, repeat the last
//! distance. The decoder refuses every stream that the reference decoder
//! refuses on its bounds (a distance before the start of the output, a
//! state outside its table, a table whose frequencies sum past its states,
//! a count past a block's limits), and some that it accepts: a block whose
//! output is not the size its header says, a match that runs past the end
//! of its block's literals, and padding bits that are not zero. The output
//! never grows past the limit that the caller gives.
//!
//! Sources (`hv/docs/plans/phase-macos-m1/DESIGN.md`, "Sources"): T7, the
//! reference implementation `lzfse/lzfse` at `e634ca5` (BSD-3-Clause,
//! `LICENSE` checked): the block headers, the bit order of the FSE streams,
//! the construction of the decoder tables from the frequencies, the prefix
//! code of the `bvx2` tables, the base values and extra bits of L, M and D,
//! and the LZVN opcodes. Read for facts, nothing copied: the code here is
//! our own, and its tests compare it with streams that the reference
//! encoder made from made-up bytes (`lzfse/fixtures/README.md`).

/// The magics of the blocks, as the little-endian word of their four
/// bytes.
const END: u32 = u32::from_le_bytes(*b"bvx$");
const RAW: u32 = u32::from_le_bytes(*b"bvx-");
const V1: u32 = u32::from_le_bytes(*b"bvx1");
const V2: u32 = u32::from_le_bytes(*b"bvx2");
const LZVN: u32 = u32::from_le_bytes(*b"bvxn");

/// The first three bytes of every block.
pub const MAGIC_PREFIX: &[u8; 3] = b"bvx";

/// The symbols and the states of the four tables.
const L_SYMBOLS: usize = 20;
const M_SYMBOLS: usize = 20;
const D_SYMBOLS: usize = 64;
const LITERAL_SYMBOLS: usize = 256;
const L_STATES: usize = 64;
const M_STATES: usize = 64;
const D_STATES: usize = 256;
const LITERAL_STATES: usize = 1024;
const ALL_SYMBOLS: usize = L_SYMBOLS + M_SYMBOLS + D_SYMBOLS + LITERAL_SYMBOLS;

/// The most matches and literals that one LZFSE block holds.
const MATCHES_PER_BLOCK: usize = 10_000;
const LITERALS_PER_BLOCK: usize = 4 * MATCHES_PER_BLOCK;

/// The size of a `bvx1` header: seven words of counts, the bits and the
/// four states of the literals, the bits and the three states of the
/// triples, the four tables as 16-bit words, and two bytes that round the
/// header to a word.
pub const V1_HEADER: usize = 7 * 4 + 4 + 4 * 2 + 4 + 3 * 2 + ALL_SYMBOLS * 2 + 2;
/// The fixed part of a `bvx2` header: the magic, the output count and the
/// three packed words.
const V2_FIXED: usize = 4 + 4 + 3 * 8;

/// What a stream decodes to, or why it does not.
pub type Result<T> = std::result::Result<T, String>;

/// The base value and the count of extra bits of each symbol of L, M and D.
/// L and M take their symbol as their value up to 15; after that each
/// symbol starts a range of `1 << bits` values. D has four symbols per
/// count of extra bits, from 0 to 15.
fn l_table() -> [(u32, u8); L_SYMBOLS] {
    ranges([(16, 2), (20, 3), (28, 5), (60, 8)])
}

fn m_table() -> [(u32, u8); M_SYMBOLS] {
    ranges([(16, 3), (24, 5), (56, 8), (312, 11)])
}

/// L and M: the values 0 to 15 with no extra bits, then the four ranges
/// `(base, bits)`, each following the last.
fn ranges(tail: [(u32, u8); 4]) -> [(u32, u8); 20] {
    let mut table = [(0, 0); 20];
    for (symbol, entry) in table.iter_mut().enumerate().take(16) {
        *entry = (symbol as u32, 0);
    }
    for (index, range) in tail.into_iter().enumerate() {
        table[16 + index] = range;
    }
    table
}

fn d_table() -> [(u32, u8); D_SYMBOLS] {
    let mut table = [(0, 0); D_SYMBOLS];
    let mut base = 0u32;
    for (symbol, entry) in table.iter_mut().enumerate() {
        let bits = (symbol / 4) as u8;
        *entry = (base, bits);
        base += 1 << bits;
    }
    table
}

/// A bit stream read backwards: its bits are those of the payload as one
/// little-endian number, of which the top `-pad` bits of the last byte are
/// padding, and each read takes the highest bits that are left.
struct Backward<'a> {
    bytes: &'a [u8],
    /// The count of the bits that are left, from bit 0 of the payload.
    left: usize,
}

impl<'a> Backward<'a> {
    /// The stream of `bytes`, whose last byte has `-pad` padding bits on
    /// top (0 to 8), which must be zero.
    fn new(bytes: &'a [u8], pad: i32) -> Result<Self> {
        if !(-8..=0).contains(&pad) {
            return Err(format!("an FSE stream has {pad} as its final bit count"));
        }
        let unused = (-pad) as usize;
        let total = bytes.len() * 8;
        if total < unused {
            return Err("an FSE stream is shorter than its padding".into());
        }
        if unused > 0 {
            let last = u32::from(bytes[bytes.len() - 1]);
            if last >> (8 - unused) != 0 {
                return Err("the padding bits of an FSE stream are not zero".into());
            }
        }
        Ok(Self {
            bytes,
            left: total - unused,
        })
    }

    /// The next `count` bits (at most 32).
    fn read(&mut self, count: u32) -> Result<u32> {
        let count = count as usize;
        if count == 0 {
            return Ok(0);
        }
        if count > self.left {
            return Err("an FSE stream ends before its last symbol".into());
        }
        self.left -= count;
        let first = self.left / 8;
        let shift = self.left % 8;
        let mut word = [0u8; 8];
        let end = (first + 8).min(self.bytes.len());
        word[..end - first].copy_from_slice(&self.bytes[first..end]);
        let value = u64::from_le_bytes(word) >> shift;
        Ok((value & ((1u64 << count) - 1)) as u32)
    }
}

/// The shift of a symbol of frequency `f` in a table of `states` states,
/// and the first of its states whose shift is one less: the construction of
/// the reference's decoder tables, which the encoder mirrors.
fn shape(f: usize, states: usize) -> (u32, usize) {
    let k = f.leading_zeros() - states.leading_zeros();
    let j0 = ((2 * states) >> k) - f;
    (k, j0)
}

/// Check that `freq` sums to at most `states`.
fn check_freq(freq: &[u16], states: usize, name: &str) -> Result<()> {
    let sum: usize = freq.iter().map(|f| usize::from(*f)).sum();
    if sum > states {
        return Err(format!(
            "the {name} frequencies of an LZFSE block sum to {sum}, past its {states} states"
        ));
    }
    Ok(())
}

/// One state of a literal table: the bits to read, the symbol, and the
/// base of the next state.
#[derive(Clone, Copy, Default)]
struct LiteralEntry {
    bits: u8,
    symbol: u8,
    base: u16,
}

fn literal_table(freq: &[u16]) -> Vec<LiteralEntry> {
    let mut table = vec![LiteralEntry::default(); LITERAL_STATES];
    let mut at = 0;
    for (symbol, f) in freq.iter().enumerate() {
        let f = usize::from(*f);
        if f == 0 {
            continue;
        }
        let (k, j0) = shape(f, LITERAL_STATES);
        for j in 0..f {
            table[at] = if j < j0 {
                LiteralEntry {
                    bits: k as u8,
                    symbol: symbol as u8,
                    base: (((f + j) << k) - LITERAL_STATES) as u16,
                }
            } else {
                LiteralEntry {
                    bits: (k - 1) as u8,
                    symbol: symbol as u8,
                    base: ((j - j0) << (k - 1)) as u16,
                }
            };
            at += 1;
        }
    }
    table
}

/// One state of an L, M or D table: the bits to read in all (the state's
/// and the value's), the value's share of them, the base of the next state
/// and the base of the value.
#[derive(Clone, Copy, Default)]
struct ValueEntry {
    total: u8,
    value_bits: u8,
    base: u16,
    value: u32,
}

fn value_table(freq: &[u16], states: usize, symbols: &[(u32, u8)]) -> Vec<ValueEntry> {
    let mut table = vec![ValueEntry::default(); states];
    let mut at = 0;
    for (symbol, f) in freq.iter().enumerate() {
        let f = usize::from(*f);
        if f == 0 {
            continue;
        }
        let (k, j0) = shape(f, states);
        let (value, value_bits) = symbols[symbol];
        for j in 0..f {
            let (bits, base) = if j < j0 {
                (k, ((f + j) << k) - states)
            } else {
                (k - 1, (j - j0) << (k - 1))
            };
            table[at] = ValueEntry {
                total: bits as u8 + value_bits,
                value_bits,
                base: base as u16,
                value,
            };
            at += 1;
        }
    }
    table
}

fn decode_value(table: &[ValueEntry], state: &mut usize, input: &mut Backward) -> Result<u32> {
    let entry = table[*state];
    let bits = input.read(u32::from(entry.total))?;
    *state = usize::from(entry.base) + (bits >> entry.value_bits) as usize;
    if *state >= table.len() {
        return Err("an LZFSE state runs past its table".into());
    }
    Ok(entry.value + (bits & ((1 << entry.value_bits) - 1)))
}

/// The header of an LZFSE block, in the form of `bvx1`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockHeader {
    pub raw_bytes: u32,
    pub literals: u32,
    pub matches: u32,
    pub literal_payload: u32,
    pub lmd_payload: u32,
    pub literal_bits: i32,
    pub literal_state: [u16; 4],
    pub lmd_bits: i32,
    pub l_state: u16,
    pub m_state: u16,
    pub d_state: u16,
    /// The four tables in the order L, M, D, literals.
    pub freq: Vec<u16>,
}

impl BlockHeader {
    fn l_freq(&self) -> &[u16] {
        &self.freq[..L_SYMBOLS]
    }
    fn m_freq(&self) -> &[u16] {
        &self.freq[L_SYMBOLS..L_SYMBOLS + M_SYMBOLS]
    }
    fn d_freq(&self) -> &[u16] {
        &self.freq[L_SYMBOLS + M_SYMBOLS..L_SYMBOLS + M_SYMBOLS + D_SYMBOLS]
    }
    fn literal_freq(&self) -> &[u16] {
        &self.freq[L_SYMBOLS + M_SYMBOLS + D_SYMBOLS..]
    }

    /// The header as `bvx1` writes it.
    pub fn encode_v1(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(V1_HEADER);
        for word in [
            V1,
            self.raw_bytes,
            self.literal_payload + self.lmd_payload,
            self.literals,
            self.matches,
            self.literal_payload,
            self.lmd_payload,
        ] {
            out.extend(word.to_le_bytes());
        }
        out.extend(self.literal_bits.to_le_bytes());
        for state in self.literal_state {
            out.extend(state.to_le_bytes());
        }
        out.extend(self.lmd_bits.to_le_bytes());
        for state in [self.l_state, self.m_state, self.d_state] {
            out.extend(state.to_le_bytes());
        }
        for f in &self.freq {
            out.extend(f.to_le_bytes());
        }
        out.resize(V1_HEADER, 0);
        out
    }

    fn check(&self) -> Result<()> {
        if self.literals as usize > LITERALS_PER_BLOCK {
            return Err(format!(
                "an LZFSE block has {} literals, more than {LITERALS_PER_BLOCK}",
                self.literals
            ));
        }
        if !self.literals.is_multiple_of(4) {
            return Err("the literal count of an LZFSE block is not a multiple of 4".into());
        }
        if self.matches as usize > MATCHES_PER_BLOCK {
            return Err(format!(
                "an LZFSE block has {} matches, more than {MATCHES_PER_BLOCK}",
                self.matches
            ));
        }
        if self
            .literal_state
            .iter()
            .any(|s| usize::from(*s) >= LITERAL_STATES)
            || usize::from(self.l_state) >= L_STATES
            || usize::from(self.m_state) >= M_STATES
            || usize::from(self.d_state) >= D_STATES
        {
            return Err("an initial state of an LZFSE block is outside its table".into());
        }
        check_freq(self.l_freq(), L_STATES, "L")?;
        check_freq(self.m_freq(), M_STATES, "M")?;
        check_freq(self.d_freq(), D_STATES, "D")?;
        check_freq(self.literal_freq(), LITERAL_STATES, "literal")
    }
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> Result<u32> {
    bytes
        .get(at..at + 4)
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
        .ok_or_else(|| {
            format!(
                "the LZFSE stream ends at {:#x}, inside a block header",
                bytes.len()
            )
        })
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
}

/// Read a `bvx1` header at the start of `block`.
fn header_v1(block: &[u8]) -> Result<BlockHeader> {
    if block.len() < V1_HEADER {
        return Err("the LZFSE stream ends inside a bvx1 header".into());
    }
    let word =
        |index: usize| u32::from_le_bytes(block[index * 4..index * 4 + 4].try_into().unwrap());
    let freq = (0..ALL_SYMBOLS)
        .map(|i| u16_at(block, 50 + 2 * i))
        .collect();
    Ok(BlockHeader {
        raw_bytes: word(1),
        literals: word(3),
        matches: word(4),
        literal_payload: word(5),
        lmd_payload: word(6),
        literal_bits: word(7) as i32,
        literal_state: [
            u16_at(block, 32),
            u16_at(block, 34),
            u16_at(block, 36),
            u16_at(block, 38),
        ],
        lmd_bits: i32::from_le_bytes(block[40..44].try_into().unwrap()),
        l_state: u16_at(block, 44),
        m_state: u16_at(block, 46),
        d_state: u16_at(block, 48),
        freq,
    })
}

/// One value of the prefix code of a `bvx2` table, from the low bits of
/// `bits`: the value and the bits that it takes.
fn freq_value(bits: u32) -> (u16, u32) {
    if bits & 1 == 0 {
        (((bits >> 1) & 1) as u16, 2)
    } else if bits & 3 == 1 {
        (2 + ((bits >> 2) & 1) as u16, 3)
    } else if bits & 7 == 3 {
        (4 + ((bits >> 3) & 3) as u16, 5)
    } else if bits & 15 == 7 {
        (8 + ((bits >> 4) & 15) as u16, 8)
    } else {
        (24 + ((bits >> 4) & 0x3ff) as u16, 14)
    }
}

/// Read a `bvx2` header at the start of `block`, and its size.
pub fn header_v2(block: &[u8]) -> Result<(BlockHeader, usize)> {
    if block.len() < V2_FIXED {
        return Err("the LZFSE stream ends inside a bvx2 header".into());
    }
    let field = |word: u64, at: u32, bits: u32| ((word >> at) & ((1 << bits) - 1)) as u32;
    let (v0, v1, v2) = (u64_at(block, 8), u64_at(block, 16), u64_at(block, 24));
    let size = field(v2, 0, 32) as usize;
    if size < V2_FIXED || size > block.len() {
        return Err(format!(
            "a bvx2 header has the size {size:#x}, outside its fixed part and the stream"
        ));
    }
    let mut freq = vec![0u16; ALL_SYMBOLS];
    let table = &block[V2_FIXED..size];
    if !table.is_empty() {
        let mut accum = 0u32;
        let mut have = 0u32;
        let mut next = 0;
        for slot in freq.iter_mut() {
            while next < table.len() && have + 8 <= 32 {
                accum |= u32::from(table[next]) << have;
                have += 8;
                next += 1;
            }
            let (value, bits) = freq_value(accum);
            if bits > have {
                return Err("the tables of a bvx2 header end inside a value".into());
            }
            *slot = value;
            accum >>= bits;
            have -= bits;
        }
        if have >= 8 || next != table.len() {
            return Err("the tables of a bvx2 header do not fill its size".into());
        }
    }
    let header = BlockHeader {
        raw_bytes: u32_at(block, 4)?,
        literals: field(v0, 0, 20),
        literal_payload: field(v0, 20, 20),
        matches: field(v0, 40, 20),
        literal_bits: field(v0, 60, 3) as i32 - 7,
        literal_state: [
            field(v1, 0, 10) as u16,
            field(v1, 10, 10) as u16,
            field(v1, 20, 10) as u16,
            field(v1, 30, 10) as u16,
        ],
        lmd_payload: field(v1, 40, 20),
        lmd_bits: field(v1, 60, 3) as i32 - 7,
        l_state: field(v2, 32, 10) as u16,
        m_state: field(v2, 42, 10) as u16,
        d_state: field(v2, 52, 10) as u16,
        freq,
    };
    Ok((header, size))
}

/// The output, which never grows past its limit.
struct Output {
    bytes: Vec<u8>,
    limit: usize,
}

impl Output {
    fn room(&self, count: usize) -> Result<()> {
        if count > self.limit - self.bytes.len() {
            return Err(format!(
                "the LZFSE stream decodes to more than {:#x} bytes",
                self.limit
            ));
        }
        Ok(())
    }

    fn literal(&mut self, bytes: &[u8]) -> Result<()> {
        self.room(bytes.len())?;
        self.bytes.extend_from_slice(bytes);
        Ok(())
    }

    /// Copy `count` bytes from `distance` back, byte by byte in effect: a
    /// distance shorter than the count repeats its bytes.
    fn copy(&mut self, distance: usize, count: usize) -> Result<()> {
        if distance == 0 || distance > self.bytes.len() {
            return Err(format!(
                "an LZFSE match reaches {distance:#x} bytes back, past the start of the output"
            ));
        }
        self.room(count)?;
        let start = self.bytes.len() - distance;
        let mut left = count;
        while left > 0 {
            let chunk = left.min(self.bytes.len() - start);
            self.bytes.extend_from_within(start..start + chunk);
            left -= chunk;
        }
        Ok(())
    }
}

/// Decode an LZFSE block of `header` whose payload is `payload`.
fn lzfse_block(header: &BlockHeader, payload: &[u8], out: &mut Output) -> Result<()> {
    header.check()?;
    let start = out.bytes.len();
    let (literal_bytes, lmd_bytes) = payload.split_at(header.literal_payload as usize);
    let table = literal_table(header.literal_freq());
    let mut input = Backward::new(literal_bytes, header.literal_bits)?;
    let mut states = header.literal_state.map(usize::from);
    let mut literals = vec![0u8; header.literals as usize];
    for chunk in literals.chunks_mut(4) {
        for (byte, state) in chunk.iter_mut().zip(states.iter_mut()) {
            let entry = table[*state];
            *byte = entry.symbol;
            *state = usize::from(entry.base) + input.read(u32::from(entry.bits))? as usize;
            if *state >= LITERAL_STATES {
                return Err("an LZFSE literal state runs past its table".into());
            }
        }
    }

    let l_table = value_table(header.l_freq(), L_STATES, &l_table());
    let m_table = value_table(header.m_freq(), M_STATES, &m_table());
    let d_table = value_table(header.d_freq(), D_STATES, &d_table());
    let mut input = Backward::new(lmd_bytes, header.lmd_bits)?;
    let (mut l, mut m, mut d) = (
        usize::from(header.l_state),
        usize::from(header.m_state),
        usize::from(header.d_state),
    );
    let mut distance: Option<usize> = None;
    let mut next = 0usize;
    for _ in 0..header.matches {
        let length = decode_value(&l_table, &mut l, &mut input)? as usize;
        let count = decode_value(&m_table, &mut m, &mut input)? as usize;
        let new = decode_value(&d_table, &mut d, &mut input)? as usize;
        if new != 0 {
            distance = Some(new);
        }
        let literal = literals
            .get(next..next + length)
            .ok_or("an LZFSE match runs past the literals of its block")?;
        out.literal(literal)?;
        next += length;
        if count > 0 {
            let distance = distance.ok_or("the first LZFSE match repeats a distance it lacks")?;
            out.copy(distance, count)?;
        }
    }
    let made = out.bytes.len() - start;
    if made != header.raw_bytes as usize {
        return Err(format!(
            "an LZFSE block decodes to {made:#x} bytes, and its header says {:#x}",
            header.raw_bytes
        ));
    }
    Ok(())
}

/// Decode an LZVN block whose opcodes are `src`, to `raw` bytes. In a
/// block of a stream the end opcode is exactly 8 bytes before the end of
/// `src`; in a bare stream ([`lzvn`]) the bytes after it are not read.
fn lzvn_block(src: &[u8], raw: usize, out: &mut Output) -> Result<()> {
    lzvn_ops(src, raw, out, true)
}

/// Decode a bare LZVN stream `src` with no block header, to exactly `raw`
/// bytes: the form of a compressed file's chunk (card MC12-u). What follows
/// the end opcode is not read: the chunk of the real firmlink list has 44
/// bytes after it.
pub fn lzvn(src: &[u8], raw: usize) -> Result<Vec<u8>> {
    let mut out = Output {
        bytes: Vec::new(),
        limit: raw,
    };
    out.room(raw)?;
    lzvn_ops(src, raw, &mut out, false)?;
    Ok(out.bytes)
}

fn lzvn_ops(src: &[u8], raw: usize, out: &mut Output, strict: bool) -> Result<()> {
    let start = out.bytes.len();
    let mut at = 0usize;
    let mut distance = 0usize;
    let byte = |at: usize| -> Result<u8> {
        src.get(at)
            .copied()
            .ok_or_else(|| "an LZVN block ends inside an opcode".to_string())
    };
    loop {
        let op = byte(at)?;
        // (opcode length, literal, match, new distance)
        let (len, literal, count, new): (usize, usize, usize, Option<usize>) = match op {
            0x70..=0x7f | 0xd0..=0xdf => {
                return Err(format!("an LZVN block has the undefined opcode {op:#04x}"));
            }
            0xa0..=0xbf => {
                let word = usize::from(u16::from_le_bytes([byte(at + 1)?, byte(at + 2)?]));
                let count = ((usize::from(op & 7) << 2) | (word & 3)) + 3;
                (3, usize::from((op >> 3) & 3), count, Some(word >> 2))
            }
            0xe0 => (2, usize::from(byte(at + 1)?) + 16, 0, None),
            0xe1..=0xef => (1, usize::from(op & 15), 0, None),
            0xf0 => (2, 0, usize::from(byte(at + 1)?) + 16, None),
            0xf1..=0xff => (1, 0, usize::from(op & 15), None),
            _ if op & 7 == 7 => {
                let word = usize::from(u16::from_le_bytes([byte(at + 1)?, byte(at + 2)?]));
                (
                    3,
                    usize::from(op >> 6),
                    usize::from((op >> 3) & 7) + 3,
                    Some(word),
                )
            }
            0x06 => {
                if strict && src.len() != at + 8 {
                    return Err(format!(
                        "an LZVN block's end is not 8 bytes before its payload's (the end at byte {at} of {}, {} bytes decoded of {raw})",
                        src.len(),
                        out.bytes.len() - start
                    ));
                }
                break;
            }
            0x0e | 0x16 => (1, 0, 0, None),
            _ if op & 7 == 6 && (0x1e..=0x3e).contains(&op) => {
                return Err(format!("an LZVN block has the undefined opcode {op:#04x}"));
            }
            _ if op & 7 == 6 => (
                1,
                usize::from(op >> 6),
                usize::from((op >> 3) & 7) + 3,
                None,
            ),
            _ => {
                let low = usize::from(byte(at + 1)?);
                let d = (usize::from(op & 7) << 8) | low;
                (
                    2,
                    usize::from(op >> 6),
                    usize::from((op >> 3) & 7) + 3,
                    Some(d),
                )
            }
        };
        at += len;
        let bytes = src
            .get(at..at + literal)
            .ok_or("an LZVN literal runs past its block")?;
        out.literal(bytes)?;
        at += literal;
        if let Some(new) = new {
            distance = new;
        }
        if count > 0 {
            out.copy(distance, count)?;
        }
        if out.bytes.len() - start > raw {
            return Err("an LZVN block decodes to more than its header says".into());
        }
    }
    let made = out.bytes.len() - start;
    if made != raw {
        return Err(format!(
            "an LZVN block decodes to {made:#x} bytes, and its header says {raw:#x}"
        ));
    }
    Ok(())
}

/// Decode the LZFSE stream `input`, to at most `limit` bytes. Bytes after
/// its end block are refused.
pub fn decode(input: &[u8], limit: usize) -> Result<Vec<u8>> {
    let mut out = Output {
        bytes: Vec::new(),
        limit,
    };
    let mut at = 0usize;
    loop {
        let magic = u32_at(input, at)?;
        let block = &input[at..];
        match magic {
            END => {
                at += 4;
                if at != input.len() {
                    return Err(format!(
                        "the LZFSE stream has {:#x} bytes after its end",
                        input.len() - at
                    ));
                }
                return Ok(out.bytes);
            }
            RAW => {
                let count = u32_at(block, 4)? as usize;
                let bytes = block
                    .get(8..8usize.saturating_add(count))
                    .ok_or("a raw LZFSE block runs past the end of the stream")?;
                out.literal(bytes)?;
                at += 8 + count;
            }
            LZVN => {
                let raw = u32_at(block, 4)? as usize;
                let payload = u32_at(block, 8)? as usize;
                let src = block
                    .get(12..12usize.saturating_add(payload))
                    .ok_or("an LZVN block runs past the end of the stream")?;
                out.room(raw)?;
                lzvn_block(src, raw, &mut out)?;
                at += 12 + payload;
            }
            V1 | V2 => {
                let (header, size) = if magic == V1 {
                    (header_v1(block)?, V1_HEADER)
                } else {
                    header_v2(block)?
                };
                let payload_len = header.literal_payload as usize + header.lmd_payload as usize;
                let payload = block
                    .get(size..size + payload_len)
                    .ok_or("an LZFSE block runs past the end of the stream")?;
                out.room(header.raw_bytes as usize)?;
                lzfse_block(&header, payload, &mut out)?;
                at += size + payload_len;
            }
            _ => {
                return Err(format!("the LZFSE stream has no block magic at {at:#x}"));
            }
        }
    }
}

#[cfg(test)]
mod tests;
