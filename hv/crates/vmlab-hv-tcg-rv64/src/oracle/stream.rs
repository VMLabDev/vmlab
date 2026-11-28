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
    /// The loads and stores of every width, 32-bit and 16-bit, aligned and
    /// misaligned, `lr`, `sc` and the AMOs, the fences and `fence.i` after
    /// a store into the code: the group of card C2.
    Memory,
    /// `Memory` without an `sc` to another address in the reservation set
    /// of its `lr`: the 3a interpreter matches a reservation by its exact
    /// address, where the model of `rv64-3b.json` matches the set.
    MemoryExact,
}

/// The loads and stores of RV64I.
pub const LOADS_AND_STORES: &[Mnemonic] = &[
    Mnemonic::Lb,
    Mnemonic::Lh,
    Mnemonic::Lw,
    Mnemonic::Ld,
    Mnemonic::Lbu,
    Mnemonic::Lhu,
    Mnemonic::Lwu,
    Mnemonic::Sb,
    Mnemonic::Sh,
    Mnemonic::Sw,
    Mnemonic::Sd,
];

/// The mnemonics of a group that a stream holds.
pub fn mnemonics(group: Group) -> Vec<Mnemonic> {
    match group {
        Group::Memory | Group::MemoryExact => LOADS_AND_STORES
            .iter()
            .copied()
            .chain(
                templates()
                    .keys()
                    .copied()
                    .filter(|m| m.format() == Format::Atomic),
            )
            .chain([
                Mnemonic::Fence,
                Mnemonic::FenceTso,
                Mnemonic::Pause,
                Mnemonic::FenceI,
            ])
            .collect(),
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
/// `c.` before it for a 16-bit one. A 16-bit load or store through `sp`
/// (`c.lwsp`, `c.ldsp`, `c.swsp`, `c.sdsp`) has a form of its own: its base
/// is `x2`, which the other 16-bit loads and stores cannot name.
pub fn form(insn: &Instruction) -> String {
    let name = format!("{:?}", insn.mnemonic).to_lowercase();
    if insn.len != 2 {
        return name;
    }
    if insn.rs1 == 2 && LOADS_AND_STORES.contains(&insn.mnemonic) {
        format!("c.{name}sp")
    } else {
        format!("c.{name}")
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
    if group != Group::Integer {
        return memory_stream(group == Group::MemoryExact, seed, count);
    }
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

/// The bytes of the data window of a memory stream: after its code, at an
/// address aligned to 16, so that its accesses take every offset in a
/// granule of 16 (`exec.rs`, `GRANULE`) and cross one.
pub const WINDOW: u64 = 256;

/// A 16-bit load or store of the memory group: c.lw, c.ld, c.sw, c.sd and
/// their four `sp` forms.
const COMPRESSED_MEMORY: &[(Mnemonic, bool)] = &[
    (Mnemonic::Lw, false),
    (Mnemonic::Ld, false),
    (Mnemonic::Sw, false),
    (Mnemonic::Sd, false),
    (Mnemonic::Lw, true),
    (Mnemonic::Ld, true),
    (Mnemonic::Sw, true),
    (Mnemonic::Sd, true),
];

/// The bytes that `m` accesses.
pub fn access_bytes(m: Mnemonic) -> u64 {
    use Mnemonic::*;
    match m {
        Lb | Lbu | Sb => 1,
        Lh | Lhu | Sh => 2,
        Lw | Lwu | Sw | LrW | ScW | AmoswapW | AmoaddW | AmoxorW | AmoandW | AmoorW | AmominW
        | AmomaxW | AmominuW | AmomaxuW => 4,
        _ => 8,
    }
}

/// An offset into the window for an access of `bytes`: aligned to it half
/// of the time, else any offset that keeps the access inside the window.
fn window_offset(rng: &mut Rng, bytes: u64, aligned: bool) -> u64 {
    if aligned || rng.below(2) == 0 {
        rng.below(WINDOW / bytes) * bytes
    } else {
        rng.below(WINDOW - bytes + 1)
    }
}

/// `auipc t, 0; addi t, t, 0`, which the layout patches to put an address
/// of the window into `t`.
fn address_prefix(t: u8) -> Vec<u8> {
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
    words
}

/// A memory item: `t` loaded with the window's address `offset - imm`,
/// then `access`.
fn memory_item(t: u8, offset: u64, imm: i64, access: &[u8]) -> MemoryItem {
    let mut words = address_prefix(t);
    words.extend_from_slice(access);
    MemoryItem {
        words,
        data: Some((t, offset as i64 - imm)),
    }
}

/// One item of a memory stream: its bytes, and for an access the register
/// of its address prefix and the offset into the window that the prefix
/// puts into it.
struct MemoryItem {
    words: Vec<u8>,
    data: Option<(u8, i64)>,
}

/// A store into the code of the stream and the `fence.i` that makes the
/// hart fetch it: `auipc t, 0; addi t, t, 24; lui r; addiw r` (the new
/// instruction, an `addi`), `sw r, 0(t); fence.i`, and the `nop` that the
/// store replaces.
fn code_store(rng: &mut Rng) -> MemoryItem {
    let t = 1 + rng.below(31) as u8;
    let r = loop {
        let r = 1 + rng.below(31) as u8;
        if r != t {
            break r;
        }
    };
    let new = encode(Mnemonic::Addi, register(rng), register(rng), 0, imm12(rng)).expect("addi")
        as i32 as i64;
    let high = (new + 0x800) >> 12;
    let low = new - (high << 12);
    let upper = ((high << 12) as u32 as i32) as i64;
    let mut words = Vec::new();
    for word in [
        encode(Mnemonic::Auipc, t, 0, 0, 0).expect("auipc"),
        encode(Mnemonic::Addi, t, t, 0, 24).expect("addi"),
        encode(Mnemonic::Lui, r, 0, 0, upper).expect("lui"),
        encode(Mnemonic::Addiw, r, r, 0, low).expect("addiw"),
        encode(Mnemonic::Sw, 0, t, r, 0).expect("sw"),
        encode(Mnemonic::FenceI, 0, 0, 0, 0).expect("fence.i"),
        encode(Mnemonic::Addi, 0, 0, 0, 0).expect("nop"),
    ] {
        words.extend(word.to_le_bytes());
    }
    MemoryItem { words, data: None }
}

/// A random 16-bit load or store of the kind `(m, sp)`.
fn compressed_memory(rng: &mut Rng, m: Mnemonic, sp: bool) -> (u16, Instruction) {
    loop {
        let word = rng.next_u64() as u16;
        if word & 3 == 3 {
            continue;
        }
        let insn = compressed::expand(word);
        if insn.mnemonic == m && (insn.rs1 == 2) == sp {
            return (word, insn);
        }
    }
}

/// Make a stream of the memory group: each access after an address prefix
/// that points it into the data window, `sc` mostly a few items after an
/// `lr`, at its address, at another address of its reservation set (not
/// with `exact`), or at another set.
fn memory_stream(exact: bool, seed: u64, count: usize) -> Stream {
    use Mnemonic::*;
    let mut rng = Rng::new(seed);
    let names = mnemonics(Group::Memory);
    let mut items: Vec<MemoryItem> = Vec::new();
    // The offset and the size of the last `lr`, and the items until its
    // `sc`.
    let mut reserved: Option<(u64, u64)> = None;
    let mut pending: Option<usize> = None;
    let mut instructions = 0;
    while instructions < count {
        instructions += 1;
        if let Some(0) = pending {
            pending = None;
            let (lr_offset, lr_bytes) = reserved.expect("an lr before its sc");
            // `exact`: the width of the lr, so that the sc names its address.
            let m = match (exact, lr_bytes, rng.below(2)) {
                (true, 4, _) | (false, _, 0) => ScW,
                _ => ScD,
            };
            let bytes = access_bytes(m);
            let offset = match rng.below(20) {
                // Another address of the set of the lr: a word of it.
                0..=2 if !exact && bytes == 4 => (lr_offset & !7) | (!lr_offset & 4),
                // Another set.
                3..=5 => window_offset(&mut rng, bytes, true),
                // The address of the lr, which an sc.d needs aligned.
                _ if bytes == 8 && lr_bytes == 4 => lr_offset & !7,
                _ => lr_offset,
            };
            let t = 1 + rng.below(31) as u8;
            let word = encode(m, register(&mut rng), t, register(&mut rng), 0).expect("sc");
            items.push(memory_item(t, offset, 0, &word.to_le_bytes()));
            continue;
        }
        pending = pending.map(|n| n - 1);
        if rng.below(4) == 0 {
            let (m, sp) = rng.pick(COMPRESSED_MEMORY);
            let (word, insn) = compressed_memory(&mut rng, m, sp);
            let offset = window_offset(&mut rng, access_bytes(m), false);
            items.push(memory_item(insn.rs1, offset, insn.imm, &word.to_le_bytes()));
            continue;
        }
        let m = rng.pick(&names);
        let item = match m {
            Fence | FenceTso | Pause => MemoryItem {
                words: encode(m, 0, 0, 0, 0).expect("fence").to_le_bytes().to_vec(),
                data: None,
            },
            FenceI => code_store(&mut rng),
            _ => {
                let bytes = access_bytes(m);
                let atomic = m.format() == Format::Atomic;
                let offset = window_offset(&mut rng, bytes, atomic);
                let t = 1 + rng.below(31) as u8;
                let (rd, mut rs2) = (register(&mut rng), register(&mut rng));
                if matches!(m, LrW | LrD) {
                    // An lr has no rs2 field.
                    rs2 = 0;
                }
                let imm = if atomic { 0 } else { imm12(&mut rng) };
                if matches!(m, LrW | LrD) {
                    reserved = Some((offset, bytes));
                    if rng.below(4) != 0 {
                        pending = Some(rng.below(3) as usize);
                    }
                }
                let word = encode(m, rd, t, rs2, imm).expect("memory access");
                memory_item(t, offset, imm, &word.to_le_bytes())
            }
        };
        items.push(item);
    }
    let mut offsets = Vec::with_capacity(items.len());
    let mut at = 0usize;
    for item in &items {
        offsets.push(at);
        at += item.words.len();
    }
    let end_offset = at;
    let window = (end_offset as u64 + 4).next_multiple_of(16);
    assert!(
        window + WINDOW <= IMAGE as u64,
        "a memory stream of {count} is too long"
    );
    for (item, here) in items.iter_mut().zip(&offsets) {
        let Some((t, offset)) = item.data else {
            continue;
        };
        let full = window as i64 + offset - *here as i64;
        let high = (full + 0x800) >> 12;
        let rest = full - (high << 12);
        let auipc = encode(Auipc, t, 0, 0, high << 12).expect("auipc");
        let addi = encode(Addi, t, t, 0, rest).expect("addi");
        item.words[0..4].copy_from_slice(&auipc.to_le_bytes());
        item.words[4..8].copy_from_slice(&addi.to_le_bytes());
    }
    let mut image = vec![0u8; IMAGE];
    for (item, here) in items.iter().zip(&offsets) {
        image[*here..*here + item.words.len()].copy_from_slice(&item.words);
    }
    image[end_offset..end_offset + 4].copy_from_slice(&0x0000_006fu32.to_le_bytes());
    for byte in &mut image[window as usize..(window + WINDOW) as usize] {
        *byte = rng.next_u64() as u8;
    }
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
    fn a_memory_stream_holds_every_form_of_the_group_and_stays_in_its_image() {
        let mut forms: BTreeMap<String, u64> = BTreeMap::new();
        for seed in 0..8 {
            let s = stream(Group::Memory, seed, 400);
            let executed = crate::oracle::executed(&s, 1 << 16)
                .unwrap_or_else(|error| panic!("seed {seed}: {error}"));
            for (form, count) in executed.forms {
                *forms.entry(form).or_insert(0) += count;
            }
        }
        for m in mnemonics(Group::Memory) {
            let name = format!("{m:?}").to_lowercase();
            assert!(forms.contains_key(&name), "no {name}: {forms:?}");
        }
        for name in [
            "c.lw", "c.ld", "c.sw", "c.sd", "c.lwsp", "c.ldsp", "c.swsp", "c.sdsp",
        ] {
            assert!(forms.contains_key(name), "no {name}: {forms:?}");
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
