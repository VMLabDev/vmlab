//! The stream generator of the instruction lockstep (DESIGN.md O1, step 3):
//! random instructions of a group, 16 and 32 bits mixed, with boundary
//! values in the registers and the immediates, in a flat image. Every
//! branch and jump goes forward to an instruction of the stream, so a
//! stream ends at its last instruction, a jump to itself.
//!
//! The encodings come from the formats of `decode.rs`: a template word per
//! mnemonic, found by decoding the opcode space once, with the operand
//! fields then filled in and the result decoded again. The Sail model
//! decides whether the instruction does what the core does, and the decoder
//! test (`tests/decode_sail.rs`) whether the core decodes what Sail decodes.
//!
//! Sources read: none beyond the field layout of L2 that `decode.rs` names.

use crate::compressed;
use crate::decode::{self, Format, Instruction, Mnemonic};
use std::collections::BTreeMap;
use std::sync::OnceLock;
use vmlab_hv_lockstep::{Memory, State};

/// Where a stream image starts: the RAM of the `virt` machine.
pub const BASE: u64 = 0x8000_0000;
/// The size of a stream image.
pub const IMAGE: usize = 64 * 1024;

/// A small deterministic generator (SplitMix64), so that a stream follows
/// from its seed on every host.
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n
    }

    pub fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len() as u64) as usize]
    }
}

/// The boundary values of a 64-bit register.
pub const BOUNDARY: &[u64] = &[
    0,
    1,
    2,
    u64::MAX,
    u64::MAX - 1,
    1 << 63,
    (1 << 63) - 1,
    (1 << 63) + 1,
    0x7fff_ffff,
    0x8000_0000,
    0xffff_ffff,
    0x1_0000_0000,
    0xffff_ffff_8000_0000,
    0xffff_ffff_7fff_ffff,
    0x0000_0000_0000_ffff,
    0x8080_8080_8080_8080,
    0x0101_0101_0101_0101,
];

/// A register value: a boundary value most of the time, else random.
pub fn value(rng: &mut Rng) -> u64 {
    if rng.below(3) == 0 {
        rng.next_u64()
    } else {
        rng.pick(BOUNDARY)
    }
}

/// The group of an instruction for the lockstep.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    /// RV64I arithmetic, M, Zba, Zbb, Zbs, the branches and the jumps: the
    /// group of card C1.
    Integer,
}

/// The mnemonics of a group that a stream holds.
pub fn mnemonics(group: Group) -> Vec<Mnemonic> {
    match group {
        Group::Integer => templates()
            .keys()
            .copied()
            .filter(|m| {
                m.is_integer()
                    && !matches!(
                        m,
                        Mnemonic::Lb
                            | Mnemonic::Lh
                            | Mnemonic::Lw
                            | Mnemonic::Ld
                            | Mnemonic::Lbu
                            | Mnemonic::Lhu
                            | Mnemonic::Lwu
                            | Mnemonic::Sb
                            | Mnemonic::Sh
                            | Mnemonic::Sw
                            | Mnemonic::Sd
                    )
            })
            .chain([Mnemonic::Fence, Mnemonic::FenceTso, Mnemonic::Pause])
            .collect(),
    }
}

/// One word per mnemonic of the 32-bit map whose operand fields are zero.
pub fn templates() -> &'static BTreeMap<Mnemonic, u32> {
    static TEMPLATES: OnceLock<BTreeMap<Mnemonic, u32>> = OnceLock::new();
    TEMPLATES.get_or_init(|| {
        let mut map = BTreeMap::new();
        for opcode in 0..32u32 {
            for funct3 in 0..8u32 {
                for funct7 in 0..128u32 {
                    for rs2 in 0..32u32 {
                        let word =
                            (funct7 << 25) | (rs2 << 20) | (funct3 << 12) | (opcode << 2) | 3;
                        let insn = decode::decode32(word);
                        if insn.mnemonic != Mnemonic::Illegal {
                            map.entry(insn.mnemonic).or_insert(word);
                        }
                    }
                }
            }
        }
        map
    })
}

/// Shift-amount fields: 6 bits for the 64-bit shifts, 5 for the W forms.
fn shamt_bits(m: Mnemonic) -> Option<u32> {
    use Mnemonic::*;
    match m {
        Slli | Srli | Srai | Bclri | Bexti | Binvi | Bseti | Rori | SlliUw => Some(6),
        Slliw | Srliw | Sraiw | Roriw => Some(5),
        _ => None,
    }
}

/// Encode `m` with the given operands. `imm` is the immediate, offset or
/// shift amount as the format takes it. `None` when the result does not
/// decode back to the same instruction (an operand outside its field).
pub fn encode(m: Mnemonic, rd: u8, rs1: u8, rs2: u8, imm: i64) -> Option<u32> {
    let template = *templates().get(&m)?;
    let format = m.format();
    let mut word = template;
    let (rd, rs1, rs2) = (u32::from(rd), u32::from(rs1), u32::from(rs2));
    let imm32 = imm as u32;
    match format {
        Format::R | Format::Atomic => word |= (rd << 7) | (rs1 << 15) | (rs2 << 20),
        Format::Unary => word |= (rd << 7) | (rs1 << 15),
        Format::I => {
            word |= (rd << 7) | (rs1 << 15);
            match shamt_bits(m) {
                Some(bits) => word |= (imm32 & ((1 << bits) - 1)) << 20,
                None => word |= (imm32 & 0xfff) << 20,
            }
        }
        Format::S => {
            word |= (rs1 << 15) | (rs2 << 20);
            word |= ((imm32 >> 5) & 0x7f) << 25 | (imm32 & 0x1f) << 7;
        }
        Format::B => {
            word |= (rs1 << 15) | (rs2 << 20);
            word |= ((imm32 >> 12) & 1) << 31
                | ((imm32 >> 5) & 0x3f) << 25
                | ((imm32 >> 1) & 0xf) << 8
                | ((imm32 >> 11) & 1) << 7;
        }
        Format::U => word |= (rd << 7) | (imm32 & 0xffff_f000),
        Format::J => {
            word |= rd << 7;
            word |= ((imm32 >> 20) & 1) << 31
                | ((imm32 >> 1) & 0x3ff) << 21
                | ((imm32 >> 11) & 1) << 20
                | ((imm32 >> 12) & 0xff) << 12;
        }
        Format::System | Format::Csr | Format::R4 => {}
    }
    let decoded = decode::decode32(word);
    (decoded.mnemonic == m
        && (format == Format::System || decoded.imm == imm || shamt_bits(m).is_some()))
    .then_some(word)
}

/// A 12-bit immediate, biased to its boundaries.
fn imm12(rng: &mut Rng) -> i64 {
    match rng.below(4) {
        0 => rng.pick(&[0, 1, -1, 2047, -2048, 2046, -2047]),
        _ => (rng.below(4096) as i64) - 2048,
    }
}

/// A shift amount below `limit`, biased to its boundaries.
fn shamt(rng: &mut Rng, limit: i64) -> i64 {
    if rng.below(2) == 0 {
        rng.pick(&[0, 1, limit - 1, limit / 2, limit / 2 - 1])
    } else {
        rng.below(limit as u64) as i64
    }
}

/// One instruction of a stream before its layout: its bytes, and for a
/// branch or a jump the number of instructions that it skips.
#[derive(Clone, Debug)]
struct Item {
    words: Vec<u8>,
    /// For a forward branch: the index of the parcel to patch and how many
    /// items it skips (1 to 3).
    skip: Option<(Patch, usize)>,
}

#[derive(Clone, Copy, Debug)]
enum Patch {
    /// A 32-bit branch or `jal` at this byte offset of the item.
    Wide(Mnemonic, u8, u8, u8, usize),
    /// `c.j`, `c.beqz` or `c.bnez` at this offset, with its register.
    Narrow(u8, u8, usize),
    /// `addi rX, rX, offset` of an `auipc`, `addi`, jump sequence at this
    /// offset, whose offset counts from the `auipc` at `from`; `low` is
    /// added to the target (the bit that `jalr` clears).
    Add(u8, usize, usize, i64),
}

/// A stream: the image, the state it starts from, and the address of its
/// last instruction.
#[derive(Clone, Debug)]
pub struct Stream {
    pub memory: Memory,
    pub initial: State,
    pub end: u64,
    /// How many instructions of each form the stream holds, by name.
    pub forms: BTreeMap<String, u64>,
}

/// The name of the form of an instruction for the counts: the mnemonic, and
/// `c.` before it for a 16-bit one.
pub fn form(insn: &Instruction) -> String {
    let name = format!("{:?}", insn.mnemonic).to_lowercase();
    if insn.len == 2 {
        format!("c.{name}")
    } else {
        name
    }
}

fn register(rng: &mut Rng) -> u8 {
    rng.below(32) as u8
}

/// The expansions of the 16-bit instructions of the integer group that are
/// no load, store, jump or branch, each with its own share of a stream.
const COMPRESSED: &[Mnemonic] = &[
    Mnemonic::Addi,
    Mnemonic::Addiw,
    Mnemonic::Lui,
    Mnemonic::Srli,
    Mnemonic::Srai,
    Mnemonic::Andi,
    Mnemonic::Sub,
    Mnemonic::Xor,
    Mnemonic::Or,
    Mnemonic::And,
    Mnemonic::Subw,
    Mnemonic::Addw,
    Mnemonic::Slli,
    Mnemonic::Add,
];

/// A random 16-bit instruction that expands to one of `COMPRESSED`, the
/// expansion picked first so that each has the same share.
fn compressed_integer(rng: &mut Rng) -> u16 {
    let want = rng.pick(COMPRESSED);
    loop {
        let word = rng.next_u64() as u16;
        if word & 3 == 3 {
            continue;
        }
        if compressed::expand(word).mnemonic == want {
            return word;
        }
    }
}

/// `c.j`, `c.beqz rs1'` or `c.bnez rs1'` with the offset `offset`.
pub fn compressed_branch(kind: u8, register: u8, offset: i64) -> u16 {
    let o = offset as u32;
    let bit = |n: u32| (o >> n) & 1;
    let word = match kind {
        0 => {
            0b101 << 13
                | bit(11) << 12
                | bit(4) << 11
                | ((o >> 8) & 3) << 9
                | bit(10) << 8
                | bit(6) << 7
                | bit(7) << 6
                | ((o >> 1) & 7) << 3
                | bit(5) << 2
                | 1
        }
        _ => {
            let funct3 = if kind == 1 { 0b110 } else { 0b111 };
            funct3 << 13
                | bit(8) << 12
                | ((o >> 3) & 3) << 10
                | u32::from(register - 8) << 7
                | ((o >> 6) & 3) << 5
                | ((o >> 1) & 3) << 3
                | bit(5) << 2
                | 1
        }
    };
    word as u16
}

/// Make a stream of about `count` instructions of `group` from `seed`.
pub fn stream(group: Group, seed: u64, count: usize) -> Stream {
    let mut rng = Rng::new(seed);
    let names = mnemonics(group);
    let mut items: Vec<Item> = Vec::new();
    while items.len() < count {
        // One in four is a 16-bit instruction (M2: nearly half of a boot).
        if rng.below(4) == 0 {
            // c.j, c.beqz and c.bnez, c.jr and c.jalr (one form), and the
            // fourteen forms of `COMPRESSED`: one share each.
            match rng.below(19) {
                kind @ 0..=2 => {
                    let kind = kind as u8;
                    let reg = 8 + rng.below(8) as u8;
                    items.push(Item {
                        words: compressed_branch(kind, reg, 0).to_le_bytes().to_vec(),
                        skip: Some((Patch::Narrow(kind, reg, 0), 1 + rng.below(3) as usize)),
                    });
                }
                3 | 4 => {
                    // auipc t, 0; addi t, t, off; c.jr t or c.jalr t.
                    let t = 1 + rng.below(31) as u8;
                    let mut words = Vec::new();
                    words.extend(
                        encode(Mnemonic::Auipc, t, 0, 0, 0)
                            .expect("auipc")
                            .to_le_bytes(),
                    );
                    words.extend(
                        encode(Mnemonic::Addi, t, t, 0, 0)
                            .expect("addi")
                            .to_le_bytes(),
                    );
                    let jump =
                        if rng.below(2) == 0 { 0x8002 } else { 0x9002 } | (u16::from(t) << 7);
                    words.extend(jump.to_le_bytes());
                    items.push(Item {
                        words,
                        skip: Some((Patch::Add(t, 4, 0, 0), 1 + rng.below(3) as usize)),
                    });
                }
                _ => items.push(Item {
                    words: compressed_integer(&mut rng).to_le_bytes().to_vec(),
                    skip: None,
                }),
            }
            continue;
        }
        let m = rng.pick(&names);
        let (rd, rs1, rs2) = (register(&mut rng), register(&mut rng), register(&mut rng));
        let item = match m.format() {
            Format::B | Format::J => {
                let word = encode(m, rd, rs1, rs2, 0).expect("branch template");
                Item {
                    words: word.to_le_bytes().to_vec(),
                    skip: Some((Patch::Wide(m, rd, rs1, rs2, 0), 1 + rng.below(3) as usize)),
                }
            }
            _ if m == Mnemonic::Jalr => {
                // auipc t, 0; addi t, t, off; jalr rd, imm(t), the target
                // with bit 0 set at random, which jalr clears.
                let t = 1 + rng.below(31) as u8;
                let imm = rng.pick(&[0i64, 1, -2, 2, 2047, -2048]);
                let odd = rng.below(2) as i64;
                let mut words = Vec::new();
                words.extend(
                    encode(Mnemonic::Auipc, t, 0, 0, 0)
                        .expect("auipc")
                        .to_le_bytes(),
                );
                words.extend(
                    encode(Mnemonic::Addi, t, t, 0, 0)
                        .expect("addi")
                        .to_le_bytes(),
                );
                words.extend(
                    encode(Mnemonic::Jalr, rd, t, 0, imm)
                        .expect("jalr")
                        .to_le_bytes(),
                );
                Item {
                    words,
                    skip: Some((Patch::Add(t, 4, 0, odd - imm), 1 + rng.below(3) as usize)),
                }
            }
            Format::U => {
                let imm = (value(&mut rng) as i64) & !0xfff;
                let imm = i64::from(imm as i32);
                Item {
                    words: encode(m, rd, 0, 0, imm)
                        .expect("u-type")
                        .to_le_bytes()
                        .to_vec(),
                    skip: None,
                }
            }
            Format::I => {
                let imm = match shamt_bits(m) {
                    Some(6) => shamt(&mut rng, 64),
                    Some(_) => shamt(&mut rng, 32),
                    None => imm12(&mut rng),
                };
                Item {
                    words: encode(m, rd, rs1, 0, imm)
                        .expect("i-type")
                        .to_le_bytes()
                        .to_vec(),
                    skip: None,
                }
            }
            Format::System => Item {
                words: encode(m, 0, 0, 0, 0).expect("fence").to_le_bytes().to_vec(),
                skip: None,
            },
            _ => Item {
                words: encode(m, rd, rs1, rs2, 0)
                    .expect("r-type")
                    .to_le_bytes()
                    .to_vec(),
                skip: None,
            },
        };
        items.push(item);
    }
    // Layout, then the forward offsets.
    let mut offsets = Vec::with_capacity(items.len() + 1);
    let mut at = 0usize;
    for item in &items {
        offsets.push(at);
        at += item.words.len();
    }
    offsets.push(at);
    let end_offset = at;
    let total = items.len();
    for (index, item) in items.iter_mut().enumerate() {
        let Some((patch, skip)) = item.skip else {
            continue;
        };
        let target = offsets[(index + 1 + skip).min(total)];
        let here = offsets[index];
        match patch {
            Patch::Wide(m, rd, rs1, rs2, at) => {
                let word =
                    encode(m, rd, rs1, rs2, (target - here - at) as i64).expect("forward branch");
                item.words[at..at + 4].copy_from_slice(&word.to_le_bytes());
            }
            Patch::Narrow(kind, reg, at) => {
                let word = compressed_branch(kind, reg, (target - here - at) as i64);
                item.words[at..at + 2].copy_from_slice(&word.to_le_bytes());
            }
            Patch::Add(t, at, from, low) => {
                // The `auipc` takes the high part and the `addi` the rest,
                // a 12-bit signed number.
                let full = (target - here - from) as i64 + low;
                let high = (full + 0x800) >> 12;
                let rest = full - (high << 12);
                let auipc = encode(Mnemonic::Auipc, t, 0, 0, high << 12).expect("auipc");
                let addi = encode(Mnemonic::Addi, t, t, 0, rest).expect("addi");
                item.words[from..from + 4].copy_from_slice(&auipc.to_le_bytes());
                item.words[at..at + 4].copy_from_slice(&addi.to_le_bytes());
            }
        }
    }
    let mut image = vec![0u8; IMAGE];
    let mut at = 0;
    for item in &items {
        image[at..at + item.words.len()].copy_from_slice(&item.words);
        at += item.words.len();
    }
    // The last instruction: `jal x0, 0`.
    image[end_offset..end_offset + 4].copy_from_slice(&0x0000_006fu32.to_le_bytes());
    let mut forms = BTreeMap::new();
    let mut at = 0;
    while at < end_offset {
        let low = u16::from_le_bytes([image[at], image[at + 1]]);
        let high = u16::from_le_bytes([image[at + 2], image[at + 3]]);
        let insn = decode::decode(low, high);
        *forms.entry(form(&insn)).or_insert(0) += 1;
        at += usize::from(insn.len);
    }
    let mut initial = State {
        pc: BASE,
        ..State::default()
    };
    for register in 1..32 {
        initial.gpr[register] = value(&mut rng);
    }
    for csr in super::COMPARED_CSRS {
        initial.csrs.insert(*csr, 0);
    }
    Stream {
        memory: Memory::new(BASE, image).expect("stream image"),
        initial,
        end: BASE + end_offset as u64,
        forms,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mnemonic_of_the_integer_group_has_a_template_and_round_trips() {
        let names = mnemonics(Group::Integer);
        assert!(names.len() > 80, "{} mnemonics", names.len());
        for m in names {
            let format = m.format();
            let imm = match format {
                Format::B => -8,
                Format::J => 2048,
                Format::U => -4096,
                Format::I => match shamt_bits(m) {
                    Some(_) => 5,
                    None => -3,
                },
                _ => 0,
            };
            let word = encode(m, 5, 6, 7, imm).unwrap_or_else(|| panic!("{m:?}"));
            assert_eq!(decode::decode32(word).mnemonic, m);
        }
    }

    #[test]
    fn compressed_branches_round_trip() {
        for offset in [-256i64, -2, 2, 254] {
            for kind in 1..3 {
                let insn = compressed::expand(compressed_branch(kind, 9, offset));
                assert_eq!((insn.rs1, insn.imm), (9, offset));
            }
        }
        for offset in [-2048i64, -2, 2, 2046] {
            assert_eq!(
                compressed::expand(compressed_branch(0, 0, offset)).imm,
                offset
            );
        }
    }

    #[test]
    fn a_stream_follows_from_its_seed() {
        let a = stream(Group::Integer, 7, 200);
        let b = stream(Group::Integer, 7, 200);
        assert_eq!(a.memory, b.memory);
        assert_eq!(a.initial, b.initial);
        assert!(a.forms.values().sum::<u64>() >= 200);
    }
}
