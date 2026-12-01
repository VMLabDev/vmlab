//! Streams with the MMU on (card C8, DESIGN.md O3): random translation
//! tables, and a run of loads, stores, branches, address translation
//! instructions and TLB and cache operations at addresses that those tables
//! map, do not map, or map without the permission.
//!
//! An image has four parts, all in RAM (`Layout`): the code (a vector table
//! and the stream), a page of `RET` that the stream calls through other
//! addresses, a window of data, and the translation tables. The code, the
//! `RET` page and the tables are mapped at their physical addresses, so the
//! stream runs the same with the MMU off and on. Everything else that the
//! tables map is a probe: a page or a block at another address, with any
//! descriptor.
//!
//! What a stream keeps to, because the two sides are free to differ there:
//!
//! - **A changed translation is invalidated.** After a write to a
//!   descriptor or to a control register the stream runs a TLBI that names
//!   every ASID. What a TLB holds beyond that is not a function of the
//!   architecture: QEMU's TLB and ours keep different entries.
//! - **The tables are written by one instruction of the stream only**, and
//!   no probe maps them or the code for writing.
//! - **Little-endian**, and SCTLR_EL1.SA and SA0 clear: the stack pointer
//!   alignment check is not built.
//! - **The value of a control register is the one that the stream made.**
//!   A write of a table base that is another one leaves the instructions
//!   before its TLBI to the TLB, where the two sides differ. So no return
//!   of the stream is to a state that does not exist: the exception of
//!   each instruction after it would run between the instructions that
//!   load such a value.
//! - **Code runs at one address.** QEMU keeps a translated block under its
//!   physical address and runs it at every virtual address that maps there,
//!   and the plugin then names the address of the first one. So one probe
//!   at most maps the `RET` page, the calls of the stream go there or to an
//!   address that nothing maps, and nothing else that a probe maps is run.
//!
//! `Profile` says which CPU leads. With `strict` the stream stays inside what
//! an Armv8.0 walk and the walk of a later CPU agree on, for the walk test
//! of the 16K and 64K granules against QEMU's `-cpu max`.

use super::asm::{self, op, reg};
use super::stream::{Generator, records_of, unpredictable};
use super::system::EXIT_CALL;
use crate::generated::decode::{FormatClass, decode};
use crate::lift::{IMMEDIATE_FORMATS, LOAD_STORE_FORMATS, REGISTER_FORMATS};
use crate::mmu::geometry;
use crate::sysreg::Extensions;
use std::collections::{BTreeMap, BTreeSet};

/// Where the parts of an image are, from its base, which is a multiple of
/// 32 MiB.
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    pub base: u64,
}

/// The bytes of the code, of the `RET` page, of the window and of the area
/// of the tables.
pub const CODE_BYTES: u64 = 0x1_0000;
pub const STUB_BYTES: u64 = 0x1_0000;
pub const WINDOW_BYTES: u64 = 0x4_0000;
pub const TABLES_BYTES: u64 = 0x20_0000;
/// A table has a slot of this size, whatever its granule.
const SLOT_BYTES: u64 = 0x1_0000;
/// The vector table takes the first bytes of the code.
pub const VECTORS_BYTES: u64 = 0x800;

impl Layout {
    pub fn stub(self) -> u64 {
        self.base + CODE_BYTES
    }

    pub fn window(self) -> u64 {
        self.base + 0x4_0000
    }

    pub fn tables(self) -> u64 {
        self.base + 0x20_0000
    }
}

/// Which CPU leads, and how far the stream goes.
#[derive(Clone, Copy, Debug)]
pub struct Profile {
    /// The granules that the CPU has, by their shift.
    pub granules: &'static [u32],
    /// The width of a physical address of the CPU that both sides use.
    pub pa_bits: u32,
    /// Stay inside what Armv8.0 and a later CPU agree on: no reserved value
    /// of a TCR field, no bit that a later extension gives a meaning, and
    /// no block at a level that a later extension allows.
    pub strict: bool,
    /// The system features of section N of phase-aarch64-v8x that both
    /// sides have (card Y6): the stream names their bits and operations.
    pub extensions: Extensions,
}

/// QEMU's `cortex-a53`: 4K and 64K, 40 bits.
pub const CORTEX_A53: Profile = Profile {
    granules: &[12, 16],
    pa_bits: 40,
    strict: false,
    extensions: Extensions::NONE,
};

/// The walk test against QEMU's `-cpu max`: 16K and 64K, 48 bits.
pub const MAX_WALK: Profile = Profile {
    granules: &[14, 16],
    pa_bits: 48,
    strict: true,
    extensions: Extensions::NONE,
};

/// The group walk against the leader `max` (K4 and K5 of phase-aarch64-v8x,
/// card Y7): `vmlab-v8.5` on the 16K granule alone, at the 40 bits of that
/// model, with its system features: the `TLBI` by address in 4K units and
/// the range forms in 16K pages, and the permission and access flag faults
/// of every level of a 16K walk.
pub const V8_5_WALK: Profile = Profile {
    granules: &[14],
    pa_bits: 40,
    strict: true,
    extensions: crate::sysreg::V8_5_EXTENSIONS,
};

/// The bits 47 to 12 of a descriptor.
const ADDRESS: u64 = 0x0000_ffff_ffff_f000;

/// SCTLR_EL1 of a stream without the bits that it varies: the value after
/// the reset without SA and SA0.
const SCTLR: u64 = 0x00c5_0820;
const SCTLR_M: u64 = 1;
const SCTLR_A: u64 = 1 << 1;
const SCTLR_DZE: u64 = 1 << 14;
const SCTLR_WXN: u64 = 1 << 19;
const SCTLR_UCI: u64 = 1 << 26;

/// The translation tables of an image.
struct Tables {
    next: u64,
    end: u64,
    /// Each table: its address and the shift of its granule.
    tables: Vec<(u64, u32)>,
    /// The descriptors that are not zero, by their address.
    words: BTreeMap<u64, u64>,
}

impl Tables {
    fn table(&mut self, granule: u32) -> Option<u64> {
        let at = self.next;
        if at + SLOT_BYTES > self.end {
            return None;
        }
        self.next += SLOT_BYTES;
        self.tables.push((at, granule));
        Some(at)
    }

    fn get(&self, entry: u64) -> u64 {
        self.words.get(&entry).copied().unwrap_or(0)
    }

    fn set(&mut self, entry: u64, value: u64) {
        self.words.insert(entry, value);
    }

    /// The addresses of the descriptors that a walk from `root` for `va`
    /// reads, from the first level to `leaf`, with the tables between made
    /// where they are missing. `None`: no room for a table, a level that
    /// the walk does not have, or a descriptor on the way that is no table
    /// of ours.
    fn path(
        &mut self,
        root: u64,
        granule: u32,
        input: u32,
        va: u64,
        leaf: u32,
    ) -> Option<Vec<u64>> {
        let (start, first_bits, stride) = geometry(granule, input);
        if leaf < start {
            return None;
        }
        let va = va & ((1u64 << input) - 1);
        let mut table = root;
        let mut entries = Vec::new();
        for level in start..=leaf {
            let shift = granule + stride * (3 - level);
            let bits = if level == start { first_bits } else { stride };
            let entry = table + ((va >> shift) & ((1 << bits) - 1)) * 8;
            entries.push(entry);
            if level == leaf {
                break;
            }
            let descriptor = self.get(entry);
            if descriptor == 0 {
                table = self.table(granule)?;
                self.set(entry, table | 3);
            } else if descriptor & 3 == 3 {
                table = descriptor & ADDRESS & !((1u64 << granule) - 1);
                if !self.tables.iter().any(|(at, _)| *at == table) {
                    return None;
                }
            } else {
                return None;
            }
        }
        Some(entries)
    }

    /// `count` tables of the granule side by side, aligned to their whole
    /// size: the first level of stage 2 that resolves more bits than one
    /// table holds (card Z20 of phase asahi, E9).
    fn concatenated(&mut self, granule: u32, count: u64) -> Option<u64> {
        let size = (count << granule).max(SLOT_BYTES);
        let at = self.next.next_multiple_of(size);
        if at + size > self.end {
            return None;
        }
        self.next = at + size;
        for index in 0..count {
            self.tables.push((at + (index << granule), granule));
        }
        Some(at)
    }

    /// As `path`, for a walk of stage 2 that starts at the level `start`,
    /// whose first table resolves `first_bits` bits of `ipa`.
    fn path_from(
        &mut self,
        root: u64,
        granule: u32,
        (start, first_bits): (u32, u32),
        ipa: u64,
        leaf: u32,
    ) -> Option<Vec<u64>> {
        let stride = granule - 3;
        let mut table = root;
        let mut entries = Vec::new();
        for level in start..=leaf {
            let shift = granule + stride * (3 - level);
            let bits = if level == start { first_bits } else { stride };
            let entry = table + ((ipa >> shift) & ((1 << bits) - 1)) * 8;
            entries.push(entry);
            if level == leaf {
                break;
            }
            let descriptor = self.get(entry);
            if descriptor == 0 {
                table = self.table(granule)?;
                self.set(entry, table | 3);
            } else if descriptor & 3 == 3 {
                table = descriptor & ADDRESS & !((1u64 << granule) - 1);
            } else {
                return None;
            }
        }
        Some(entries)
    }

    /// The tables as memory: address and bytes.
    fn memory(&self) -> Vec<(u64, Vec<u8>)> {
        self.tables
            .iter()
            .map(|(at, granule)| {
                let mut bytes = vec![0u8; 1 << granule];
                for (entry, value) in self.words.range(*at..*at + (1u64 << granule)) {
                    let offset = (entry - at) as usize;
                    bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
                }
                (*at, bytes)
            })
            .collect()
    }
}

/// An address that the tables of an image say something about.
#[derive(Clone, Copy, Debug)]
pub struct Probe {
    pub va: u64,
    /// The physical address of its page or block descriptor.
    pub entry: u64,
    pub level: u32,
    pub granule: u32,
    /// The bytes that the descriptor maps.
    pub span: u64,
    /// The mapping is of the `RET` page, for a call.
    pub stub: bool,
}

/// The control registers that the prelude of an image writes.
#[derive(Clone, Copy, Debug)]
pub struct Controls {
    pub tcr: u64,
    pub ttbr: [u64; 2],
    pub mair: u64,
    pub sctlr: u64,
}

/// An image with the MMU on.
#[derive(Clone, Debug)]
pub struct Image {
    /// What a round loads: address and bytes.
    pub memory: Vec<(u64, Vec<u8>)>,
    /// The first instruction.
    pub start: u64,
    pub controls: Controls,
    pub probes: Vec<Probe>,
    /// The granule of each half of the address space, by its shift.
    pub granules: [u32; 2],
    /// The controls of stage 2, for the group `el2-s2`.
    pub stage2: Option<Stage2Controls>,
}

/// What the prelude of an image of the group `el2-s2` writes at EL2 (card
/// Z20 of phase asahi, E9).
#[derive(Clone, Copy, Debug)]
pub struct Stage2Controls {
    pub vtcr: u64,
    pub vttbr: u64,
    pub hcr: u64,
    pub cnthctl: u64,
    /// The granule of stage 2, by its shift.
    pub granule: u32,
}

/// HCR_EL2.E2H and RW, which every value of the group `el2-s2` has.
const E2H: u64 = crate::sysreg::HCR_E2H;
const RW: u64 = crate::sysreg::HCR_RW;

/// The encoding of the register named `name` in the table.
#[allow(non_snake_case)]
fn ROWS_OF(name: &str) -> u16 {
    crate::sysreg::ROWS[crate::sysreg::index(name)].encoding
}

/// The vector table of a stream with the MMU on. An instruction abort
/// returns to X30: the stream calls its probes, so that is the instruction
/// after the call. An exception from EL0 that is the exit call returns to
/// EL1 with `exit_spsr`. Every other exception skips its instruction.
/// `saved_state`: the handlers clear the saved PSTATE.IL, which reads
/// SPSR_EL1 into a register. A later CPU than ours saves bits there that
/// ours does not have, so the walk test leaves that out: its streams make
/// no return that sets IL.
pub fn vector_table(exit_spsr: u16, saved_state: bool) -> Vec<u32> {
    // All ones but bit 20: 63 ones, rotated right by 43.
    let and_not_il = |rd: u32| 0x9240_0000 | 43 << 16 | 62 << 10 | rd << 5 | rd;
    // All ones but the bits 1 and 0: 62 ones, rotated right by 62.
    let and_aligned = |rd: u32| 0x9240_0000 | 62 << 16 | 61 << 10 | rd << 5 | rd;
    let mut words = Vec::new();
    for entry in 0..16 {
        let mut handler = Vec::new();
        // The synchronous entry from a lower level in AArch64.
        if entry == 8 {
            handler.extend([
                asm::mrs(16, reg::ESR_EL1),
                asm::movz(17, EXIT_CALL, 0),
                asm::movk(17, 0x5600, 1),
                asm::eor(16, 16, 17),
                asm::cbnz(16, 4),
                asm::movz(16, exit_spsr, 0),
                asm::msr(reg::SPSR_EL1, 16),
                asm::ERET,
            ]);
        }
        handler.extend([
            // The exception class without its low bit: 0x10 for an
            // instruction abort from either level.
            asm::mrs(16, reg::ESR_EL1),
            asm::lsr(17, 16, 27),
            asm::movz(16, 0x10, 0),
            asm::eor(17, 17, 16),
            asm::cbnz(17, 6),
            asm::msr(reg::ELR_EL1, 30),
            asm::mrs(16, reg::SPSR_EL1),
            and_not_il(16),
            asm::msr(reg::SPSR_EL1, 16),
            asm::ERET,
            // Clear the saved IL, and return to the instruction after the
            // one that faulted, at a multiple of four.
            asm::mrs(16, reg::SPSR_EL1),
            and_not_il(16),
            asm::msr(reg::SPSR_EL1, 16),
            asm::mrs(17, reg::ELR_EL1),
            asm::add(17, 17, 4),
            and_aligned(17),
            asm::msr(reg::ELR_EL1, 17),
            asm::ERET,
        ]);
        if !saved_state {
            for word in handler.iter_mut() {
                let reads = *word == asm::mrs(16, reg::SPSR_EL1);
                let writes = *word == asm::msr(reg::SPSR_EL1, 16) && entry != 8;
                if reads || writes || *word == and_not_il(16) {
                    *word = asm::NOP;
                }
            }
            // The exit call of the entry from EL0 still writes the state
            // that it returns to.
            if entry == 8 {
                handler[6] = asm::msr(reg::SPSR_EL1, 16);
                for word in handler.iter_mut().skip(8) {
                    if *word == asm::msr(reg::SPSR_EL1, 16) {
                        *word = asm::NOP;
                    }
                }
            }
        }
        words.extend(&handler);
        words.resize(words.len() + 32 - handler.len(), asm::NOP);
    }
    words
}

/// The simple loads and stores of a stream, with X0 as the base: the word,
/// and the bytes of the access.
const ACCESSES: [(u32, u64); 16] = [
    (0xf940_0001, 8),  // ldr x1, [x0]
    (0xf900_0001, 8),  // str x1, [x0]
    (0x3940_0001, 1),  // ldrb w1, [x0]
    (0x3900_0001, 1),  // strb w1, [x0]
    (0x7940_0001, 2),  // ldrh w1, [x0]
    (0xb940_0001, 4),  // ldr w1, [x0]
    (0xb900_0001, 4),  // str w1, [x0]
    (0xa940_0801, 16), // ldp x1, x2, [x0]
    (0xa900_0801, 16), // stp x1, x2, [x0]
    (0xf840_0801, 8),  // ldtr x1, [x0]
    (0xf800_0801, 8),  // sttr x1, [x0]
    (0x3840_0801, 1),  // ldtrb w1, [x0]
    (0x3dc0_0001, 16), // ldr q1, [x0]
    (0x3d80_0001, 16), // str q1, [x0]
    (0xc85f_7c01, 8),  // ldxr x1, [x0]
    (0xc802_7c01, 8),  // stxr w2, x1, [x0]
];

/// The cache operations of a stream that take an address.
const CACHE_BY_ADDRESS: [u16; 6] = [
    op::DC_ZVA,
    0x1bd1, // dc cvac
    0x1bd9, // dc cvau
    0x1bf1, // dc civac
    0x1ba9, // ic ivau
    0x03b1, // dc ivac
];

/// The cache operations of a stream that take no address.
const CACHE_OTHER: [u16; 5] = [
    0x03b2, // dc isw
    0x03d2, // dc csw
    0x03f2, // dc cisw
    0x0388, // ic ialluis
    0x03a8, // ic iallu
];

/// The cache operations of DPB and DPB2 (N7, card Y6): `DC CVAP` and
/// `DC CVADP`.
const CACHE_PERSIST: [u16; 2] = [0x1be1, 0x1be9];

/// The operations of SPECRES (N14, card Y6): `CFP`, `DVP` and `CPP RCTX`.
const SPECRES_OPS: [u16; 3] = [0x1b9c, 0x1b9d, 0x1b9f];

/// `AT S1E1RP` and `AT S1E1WP` (PAN2, N1, card Y6).
const AT_PAN: [u16; 2] = [0x03c8, 0x03c9];

/// SCTLR_EL1.SPAN, nAA and EnRCTX (card Y6).
const SCTLR_SPAN: u64 = 1 << 23;
const SCTLR_NAA: u64 = 1 << 6;
const SCTLR_ENRCTX: u64 = 1 << 10;

/// The TLBI operations of the EL1&0 regime in Armv8.0, by op2. Each exists
/// for this CPU (CRm 7) and for all of them (CRm 3).
const TLBI_OP2: [u16; 6] = [0, 1, 2, 3, 5, 7];

struct Builder<'a> {
    generator: &'a mut Generator,
    layout: Layout,
    profile: Profile,
    tables: Tables,
    /// The descriptors that the code and the tables are reached through.
    protected: BTreeSet<u64>,
    output_bits: u32,
    probes: Vec<Probe>,
    /// A probe maps the `RET` page already.
    stub_mapped: bool,
    /// Stage 2 of the group `el2-s2`: its shape, and the descriptor of each
    /// page of the image by the address of the page.
    stage2: Option<Stage2Plan>,
    stage2_pages: BTreeMap<u64, u64>,
}

/// The shape of the tables of stage 2 of an image (card Z20 of phase asahi,
/// E9): the first table, the granule, the first level and the bits that it
/// resolves, and VTCR_EL2 without its random bits.
#[derive(Clone, Copy, Debug)]
struct Stage2Plan {
    root: u64,
    granule: u32,
    start: u32,
    first_bits: u32,
    vtcr: u64,
    /// The tables of stage 1 that existed when stage 2 was made: the slots
    /// after them hold only tables of the probes and of stage 2.
    slots_before: u64,
}

/// The MemAttr of a descriptor of stage 2 for Normal memory, Write-Back.
const S2_NORMAL: u64 = 0b1111 << 2;
/// S2AP: read, write.
const S2_READ: u64 = 1 << 6;
const S2_WRITE: u64 = 1 << 7;
/// The access flag, and Inner Shareable.
const S2_AF: u64 = 1 << 10;
const S2_INNER: u64 = 3 << 8;
/// XN of Armv8.0.
const S2_XN: u64 = 1 << 54;

impl Builder<'_> {
    /// The stream runs at EL2 (the group `el2-mmu`). The group `el2-s2`
    /// starts at EL2 too, and runs its stream at EL1 under stage 2.
    fn at_el2(&self) -> bool {
        self.generator.el2 && !self.generator.stage2
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.generator.rng.below(bound)
    }

    fn chance(&mut self, numerator: u64, denominator: u64) -> bool {
        self.generator.rng.chance(numerator, denominator)
    }

    /// Map `bytes` at `pa` to the same virtual address in the lower half,
    /// with the descriptor bits `attributes`.
    fn identity(
        &mut self,
        root: u64,
        granule: u32,
        input: u32,
        pa: u64,
        bytes: u64,
        attributes: u64,
    ) {
        let page = 1u64 << granule;
        let mut at = pa & !(page - 1);
        while at < pa + bytes {
            let entries = self
                .tables
                .path(root, granule, input, at, 3)
                .expect("the tables of an image have room for its own mapping");
            let leaf = entries[entries.len() - 1];
            self.tables.set(leaf, at | attributes | 3);
            self.protected.extend(entries);
            at += page;
        }
    }

    /// A physical address for a probe that maps `span` bytes, and whether
    /// it is the `RET` page. `stub`: it must be that page, or must not.
    fn output(&mut self, span: u64, stub: Option<bool>) -> (u64, bool) {
        let layout = self.layout;
        if stub == Some(true) {
            return (layout.stub(), true);
        }
        match self.below(20) {
            // Beyond the RAM of the machine: an external abort.
            0 | 1 => (layout.base + 0x0800_0000 + self.below(16) * span, false),
            // Wider than the output size: an address size fault.
            2 | 3 if self.output_bits < 48 => {
                let bit =
                    u64::from(self.output_bits) + self.below(u64::from(48 - self.output_bits));
                ((layout.window() & !(span - 1)) | 1 << bit, false)
            }
            4..=6 if span <= STUB_BYTES && stub.is_none() && !self.stub_mapped => {
                self.stub_mapped = true;
                (layout.stub(), true)
            }
            _ if span <= WINDOW_BYTES => {
                let pages = WINDOW_BYTES / span;
                (layout.window() + self.below(pages) * span, false)
            }
            // A block is larger than the window: it maps the RAM around the
            // image, and nothing writes through it.
            _ => (layout.base & !(span - 1), false),
        }
    }

    /// A page or block descriptor for a probe at `level`. `stub`: it must
    /// map the `RET` page, or must not.
    fn leaf(&mut self, level: u32, granule: u32, stub: Option<bool>) -> (u64, bool) {
        let stride = granule - 3;
        let span = 1u64 << (granule + stride * (3 - level));
        let (pa, stub) = self.output(span, stub);
        let mut descriptor = pa & ADDRESS & !(span - 1);
        if !self.chance(1, 12) {
            descriptor |= 1;
        }
        if level == 3 {
            descriptor |= 2;
        }
        // The access flag.
        if !self.chance(1, 8) {
            descriptor |= 1 << 10;
        }
        // AP[2:1]: EL0 access and read-only. A block maps more than the
        // window, so it is read-only. The `RET` page is never written.
        let mut permissions = self.below(4);
        if span > WINDOW_BYTES || stub {
            permissions |= 2;
        }
        descriptor |= permissions << 6;
        // UXN and PXN.
        descriptor |= self.below(4) << 53;
        // nG, the attribute index and the shareability.
        descriptor |= self.below(2) << 11 | self.below(8) << 2 | self.below(4) << 8;
        // The bits that the walk ignores: the contiguous bit, and what
        // software may use.
        if self.chance(1, 4) {
            descriptor |= self.below(2) << 52 | self.below(16) << 55;
        }
        if !self.profile.strict && self.chance(1, 8) {
            // Bits that Armv8.0 reserves or ignores, and later extensions
            // give a meaning.
            descriptor |= self.below(4) << 50 | self.below(32) << 59;
        }
        // GP (BTI, N16 of phase-aarch64-v8x, card Y14): the page is
        // guarded, half of the time and always for a block.
        if self.profile.extensions.contains(Extensions::BTI) && self.chance(1, 2) {
            descriptor |= 1 << 50;
        }
        (descriptor, stub)
    }

    /// Put probes into one half: pages next to each other, and blocks.
    fn probes(&mut self, root: u64, granule: u32, input: u32, region: u64, count: u32) {
        let page = 1u64 << granule;
        let stride = granule - 3;
        let half = 1u64 << input;
        for index in 0..count {
            // Three in four are pages, next to each other. The others are
            // blocks, further up.
            let (level, va) = if index % 4 != 3 {
                (3, region.wrapping_add(u64::from(index) * page))
            } else {
                let level = if granule == 12 && self.chance(1, 4) {
                    1
                } else {
                    2
                };
                let span = 1u64 << (granule + stride * (3 - level));
                let slot = 1 + self.below(4);
                (level, (region & !(span - 1)).wrapping_add(slot * span))
            };
            // The address stays in its half.
            let within = va & (half - 1);
            if (va ^ region) & !(half - 1) != 0 || within < (region & (half - 1)) {
                continue;
            }
            let Some(entries) = self.tables.path(root, granule, input, va, level) else {
                continue;
            };
            let entry = entries[entries.len() - 1];
            if self.protected.contains(&entry) || self.tables.get(entry) != 0 {
                continue;
            }
            let (descriptor, stub) = self.leaf(level, granule, None);
            self.tables.set(entry, descriptor);
            self.probes.push(Probe {
                va,
                entry,
                level,
                granule,
                span: 1u64 << (granule + stride * (3 - level)),
                stub,
            });
            // Something on the way to the probe, one time in five.
            if self.chance(4, 5) {
                continue;
            }
            let on_the_way: Vec<u64> = entries[..entries.len() - 1]
                .iter()
                .copied()
                .filter(|entry| !self.protected.contains(entry))
                .collect();
            if on_the_way.is_empty() {
                continue;
            }
            let entry = on_the_way[self.below(on_the_way.len() as u64) as usize];
            let old = self.tables.get(entry);
            let new = match self.below(8) {
                // No table.
                0 => 0,
                // A table beyond the output size, and one beyond the RAM.
                1 if self.output_bits < 48 => old | 1 << self.output_bits,
                2 => (self.layout.base + 0x0800_0000) | 3,
                // A block where no block exists.
                3 if !self.profile.strict => old & !2,
                // What a table descriptor takes away: APTable, UXNTable,
                // PXNTable, and NSTable, which says nothing here.
                _ => old | self.below(32) << 59,
            };
            self.tables.set(entry, new);
        }
    }

    /// The value of a register write of the stream.
    fn sctlr(&mut self, enabled: bool) -> u64 {
        let mut value = SCTLR;
        if enabled {
            value |= SCTLR_M;
        }
        for (bit, numerator, denominator) in [
            (SCTLR_WXN, 1, 4),
            (SCTLR_A, 1, 4),
            (SCTLR_UCI, 1, 2),
            (SCTLR_DZE, 1, 2),
        ] {
            if self.chance(numerator, denominator) {
                value |= bit;
            }
        }
        // The bits of the system features of the profile (card Y6): SPAN
        // clear makes every exception set PSTATE.PAN.
        let extensions = self.profile.extensions;
        if extensions.contains(Extensions::PAN) && self.chance(1, 2) {
            value &= !SCTLR_SPAN;
        }
        if extensions.contains(Extensions::LSE2) && self.chance(1, 2) {
            value |= SCTLR_NAA;
        }
        if extensions.contains(Extensions::SPECRES) && self.chance(1, 2) {
            value |= SCTLR_ENRCTX;
        }
        // BT0 and BT1 (BTI, card Y14): `PACIASP` and `PACIBSP` take a `BR`
        // from a register other than X16 and X17 only while clear.
        if extensions.contains(Extensions::BTI) {
            value |= self.below(4) << 35;
        }
        value
    }

    /// The `RET` page of a stream with BTI (card Y14): landing pads and
    /// the instructions that are compatible with every BTYPE or with none,
    /// with a `RET` at least every fourth word, so that a call that lands
    /// anywhere returns in a few instructions.
    fn landing_pads(&mut self) -> Vec<u32> {
        const PADS: [u32; 12] = [
            0xd503_241f, // bti
            0xd503_245f, // bti c
            0xd503_249f, // bti j
            0xd503_24df, // bti jc
            0xd503_233f, // paciasp
            0xd503_237f, // pacibsp
            asm::NOP,
            asm::RET,
            0xd420_0020, // brk #1
            0xd440_0000, // hlt #0
            0xd400_0001, // svc #0
            0x9100_0400, // add x0, x0, #1
        ];
        (0..STUB_BYTES / 4)
            .map(|at| {
                if at % 4 == 3 {
                    asm::RET
                } else {
                    PADS[self.below(PADS.len() as u64) as usize]
                }
            })
            .collect()
    }

    /// A call of `va` by every kind of indirect branch (BTI, card Y14):
    /// `BLR` and `BR` from X16, X17 or another register. A `BR` sets X30
    /// to the instruction after it first, which the `RET` there and an
    /// instruction abort return to.
    fn indirect_branch(&mut self, words: &mut Vec<u32>, va: u64) {
        let register = match self.below(4) {
            0 => 16,
            1 => 17,
            _ => 3 + self.below(13) as u32,
        };
        words.extend(asm::load(register, va));
        if self.chance(1, 2) {
            words.push(asm::blr(register));
        } else {
            words.push(asm::adr_after_next(30));
            words.push(asm::br(register));
        }
    }

    /// A word that sets PSTATE.PAN or UAO (card Y6), where the profile has
    /// them: `MSR PAN, #imm`, `MSR UAO, #imm` or an `MSR` of the register
    /// from X16. `None`: the profile has neither.
    fn pstate_write(&mut self, words: &mut Vec<u32>) -> Option<()> {
        let extensions = self.profile.extensions;
        let mut fields = Vec::new();
        if extensions.contains(Extensions::PAN) {
            fields.push((0xd500_409fu32, 0xc213u16, 22));
        }
        if extensions.contains(Extensions::UAO) {
            fields.push((0xd500_407f, 0xc214, 23));
        }
        if fields.is_empty() {
            return None;
        }
        let (immediate, register, bit) = fields[self.below(fields.len() as u64) as usize];
        let on = self.below(2);
        if self.chance(1, 3) {
            words.extend(asm::load(16, on << bit));
            words.push(asm::msr(register, 16));
        } else {
            words.push(immediate | (on as u32) << 8);
        }
        Some(())
    }

    fn mair(&mut self) -> u64 {
        // The code uses the index 0, which is Normal memory.
        let mut value = 0xff;
        for index in 1..8 {
            // Under stage 2 (the group `el2-s2`) stage 1 gives no Device
            // memory: QEMU 11.1.3 does not take the alignment fault of an
            // access that is not aligned to Device memory of stage 1 there
            // (`Z20-REPORT.md`, finding F3). Stage 2 gives Device memory.
            if self.generator.stage2 {
                value |= [0x44u64, 0xbb, 0xff][self.below(3) as usize] << (8 * index);
                continue;
            }
            let byte = match self.below(8) {
                0 => 0x00,
                1 => 0x04,
                2 => 0x0c,
                3 => 0x44,
                4 | 5 => 0xff,
                6 => 0xbb,
                _ => self.below(256),
            };
            value |= byte << (8 * index);
        }
        value
    }
}

impl Generator {
    /// An image with the MMU on for the CPU of `profile`, with about `count`
    /// items in its stream.
    pub fn translated_image(&mut self, layout: Layout, profile: Profile, count: usize) -> Image {
        let granule_of = |generator: &mut Generator| {
            profile.granules[generator.rng.below(profile.granules.len() as u64) as usize]
        };
        let granules = [granule_of(self), granule_of(self)];
        // The sizes of the two halves. The code is below 2 GiB, so the lower
        // half has at least 31 bits. Outside 16 to 39 the size is taken as
        // the nearest of the two.
        let mut tsz = [
            16 + self.rng.below(18) as u32,
            16 + self.rng.below(18) as u32,
        ];
        let mut written = tsz;
        if !profile.strict && self.rng.chance(1, 12) {
            written[0] = self.rng.below(16) as u32;
            tsz[0] = 16;
        }
        if !profile.strict && self.rng.chance(1, 12) {
            written[1] = if self.rng.chance(1, 2) {
                tsz[1] = 16;
                self.rng.below(16) as u32
            } else {
                tsz[1] = 39;
                40 + self.rng.below(24) as u32
            };
        }
        let input = [64 - tsz[0], 64 - tsz[1]];
        // The output size: IPS, and at most what the CPU has. A strict
        // stream names no reserved value, and no size above what both
        // sides have: a later leader has more (card Y2).
        let sizes = [32, 36, 40, 42, 44, 48, 52, 52];
        let ips = if profile.strict {
            let allowed = sizes[..6]
                .iter()
                .filter(|bits| **bits <= profile.pa_bits)
                .count();
            self.rng.below(allowed as u64)
        } else {
            self.rng.below(8)
        };
        let ips_bits = sizes[ips as usize];
        let output_bits = ips_bits.min(profile.pa_bits);
        let mut builder = Builder {
            generator: self,
            layout,
            profile,
            tables: Tables {
                next: layout.tables(),
                end: layout.tables() + TABLES_BYTES,
                tables: Vec::new(),
                words: BTreeMap::new(),
            },
            protected: BTreeSet::new(),
            output_bits,
            probes: Vec::new(),
            stub_mapped: false,
            stage2: None,
            stage2_pages: BTreeMap::new(),
        };
        let roots = [
            builder
                .tables
                .table(granules[0])
                .expect("an empty area has room"),
            builder
                .tables
                .table(granules[1])
                .expect("an empty area has room"),
        ];
        // The code and the `RET` page: read-only at both levels, executable
        // at both, global, Normal memory, with the access flag. With BTI a
        // quarter of the images guard it (card Y14): an exception return
        // with a BTYPE that a fault saved is then checked there.
        let guarded_code = profile.extensions.contains(Extensions::BTI) && builder.chance(1, 4);
        builder.identity(
            roots[0],
            granules[0],
            input[0],
            layout.base,
            CODE_BYTES + STUB_BYTES,
            1 << 10 | 3 << 6 | u64::from(guarded_code) << 50,
        );
        // The tables: for EL1 only, and never executable.
        builder.identity(
            roots[0],
            granules[0],
            input[0],
            layout.tables(),
            TABLES_BYTES,
            1 << 10 | 3 << 53,
        );
        // The tables of stage 2 (group `el2-s2`), before the probes take
        // the room of the area.
        if builder.generator.stage2 {
            builder.stage2_tables(layout);
        }
        // The probes of the lower half are above the RAM and below 2 GiB.
        // Those of the upper half are in its last GiB.
        builder.probes(roots[0], granules[0], input[0], 0x6000_0000, 12);
        builder.probes(
            roots[1],
            granules[1],
            input[1],
            u64::MAX << input[1].min(30),
            12,
        );

        // --- the control registers --------------------------------------
        let tg0 = match granules[0] {
            12 => 0,
            14 => 2,
            _ => 1,
        };
        let tg1 = match granules[1] {
            12 => 2,
            14 => 1,
            _ => 3,
        };
        let mut tcr = u64::from(written[0])
            | tg0 << 14
            | u64::from(written[1]) << 16
            | tg1 << 30
            | ips << 32
            // The cacheability and shareability of the walks say nothing here.
            | builder.below(64) << 8
            | builder.below(64) << 24
            // A1, AS, TBI0 and TBI1.
            | builder.below(2) << 22
            | builder.below(2) << 36
            | builder.below(4) << 37;
        if builder.chance(1, 16) {
            // EPD1: no walk through the upper half.
            tcr |= 1 << 23;
        }
        // HPD0 and HPD1 (N3), E0PD0 and E0PD1 (N15), where the profile has
        // them (card Y6).
        if profile.extensions.contains(Extensions::HPDS) && builder.chance(1, 3) {
            tcr |= builder.below(4) << 41;
        }
        if profile.extensions.contains(Extensions::E0PD) && builder.chance(1, 3) {
            tcr |= builder.below(4) << 55;
        }
        if !profile.strict && builder.chance(1, 8) {
            // Bits that Armv8.0 reserves.
            tcr |= builder.generator.rng.next_u64() & 0xffff_ff80_0000_0000 & !(3 << 37);
        }
        let mut ttbr = [0u64; 2];
        for (half, register) in ttbr.iter_mut().enumerate() {
            *register = roots[half] | builder.generator.rng.next_u64() << 48;
        }
        let controls = Controls {
            tcr,
            ttbr,
            mair: builder.mair(),
            sctlr: builder.sctlr(true),
        };

        // --- the code -----------------------------------------------------
        // At EL2 for the group `el2-mmu` (card Z4 of phase asahi, E8): the
        // image sets E2H and TGE first, and the EL1 names below reach the
        // registers of the regime EL2&0.
        let el2 = builder.at_el2();
        let stage2 = builder.generator.stage2;
        let exit_spsr = if el2 {
            [0x3c9, 0x3c8, 0x009, 0x149][builder.below(4) as usize]
        } else {
            [0x3c5, 0x3c4, 0x005, 0x145][builder.below(4) as usize]
        };
        let mut words = vector_table(exit_spsr, !profile.strict);
        if el2 {
            words.extend(super::system::el2::prelude());
        }
        let write = |words: &mut Vec<u32>, register: u16, value: u64| {
            words.extend(asm::load(16, value));
            words.push(asm::msr(register, 16));
        };
        let mut stage2_controls = None;
        if stage2 {
            // The group `el2-s2` (card Z20 of phase asahi, E9): the vector
            // table of EL2 follows that of EL1, and the prelude at EL2 makes
            // the tables of stage 2, writes the controls of EL1 by their
            // `_EL12` names, turns stage 2 and the traps of HCR_EL2 on and
            // returns to the stream at EL1. The handlers of the table of
            // EL1 run at EL2 the same: with E2H set their EL1 names reach
            // ESR_EL2, ELR_EL2 and SPSR_EL2.
            words.extend(vector_table(exit_spsr, !profile.strict));
            let made = builder.stage2_controls(layout);
            stage2_controls = Some(made);
            let named = |name: &str| ROWS_OF(name);
            write(&mut words, named("HCR_EL2"), E2H | RW);
            words.push(asm::ISB);
            write(&mut words, named("VBAR_EL2"), layout.base + VECTORS_BYTES);
            write(&mut words, named("CPTR_EL2"), 3 << 20);
            write(&mut words, named("CNTHCTL_EL2"), made.cnthctl);
            write(&mut words, named("MDCR_EL2"), 0);
            write(&mut words, named("VTCR_EL2"), made.vtcr);
            write(&mut words, named("VTTBR_EL2"), made.vttbr);
            write(&mut words, named("VBAR_EL12"), layout.base);
            write(&mut words, named("CPACR_EL12"), 3 << 20);
            write(&mut words, named("MAIR_EL12"), controls.mair);
            write(&mut words, named("TCR_EL12"), controls.tcr);
            write(&mut words, named("TTBR0_EL12"), controls.ttbr[0]);
            write(&mut words, named("TTBR1_EL12"), controls.ttbr[1]);
            write(&mut words, named("SCTLR_EL12"), controls.sctlr);
            write(&mut words, named("HCR_EL2"), made.hcr);
            // EL1 with SP_EL1 and every interrupt masked, at the stream.
            write(&mut words, named("SPSR_EL2"), 0x3c5);
            // ELR_EL2: the instruction after the `ERET`.
            let at = layout.base + 4 * words.len() as u64;
            let adr = builder.generator.adr(16, at, at + 12);
            words.push(adr.expect("an ADR reaches 12 bytes on"));
            words.push(asm::msr(named("ELR_EL2"), 16));
            words.push(asm::ERET);
        } else {
            write(&mut words, reg::VBAR_EL1, layout.base);
            // FP and AdvSIMD at both levels, for the vector loads and stores.
            write(&mut words, reg::CPACR_EL1, 3 << 20);
            write(&mut words, reg::MAIR_EL1, controls.mair);
            write(&mut words, reg::TCR_EL1, controls.tcr);
            write(&mut words, reg::TTBR0_EL1, controls.ttbr[0]);
            write(&mut words, reg::TTBR1_EL1, controls.ttbr[1]);
            write(&mut words, reg::SCTLR_EL1, controls.sctlr);
            words.push(asm::ISB);
        }
        let limit = (CODE_BYTES / 4) as usize - 64;
        let mut items = 0;
        let mut enabled = true;
        while items < count && words.len() < limit {
            let at = layout.base + 4 * words.len() as u64;
            builder.item(&mut words, at, roots, &mut enabled);
            items += 1;
        }
        // The stream ends in a branch to itself: a round that gets here ends
        // as a loop.
        words.push(asm::NOP);
        words.push(asm::b(0));

        let mut memory = vec![(layout.base, asm::bytes(&words))];
        // The rest of the code area is zero: nothing of an older round.
        memory[0].1.resize(CODE_BYTES as usize, 0);
        let stub = if profile.extensions.contains(Extensions::BTI) {
            builder.landing_pads()
        } else {
            vec![asm::RET; (STUB_BYTES / 4) as usize]
        };
        memory.push((layout.stub(), asm::bytes(&stub)));
        let window = (layout.window(), WINDOW_BYTES);
        memory.push((
            layout.window(),
            builder
                .generator
                .memory_bytes(window, WINDOW_BYTES as usize),
        ));
        memory.extend(builder.tables.memory());
        Image {
            memory,
            start: layout.base + VECTORS_BYTES * if stage2 { 2 } else { 1 },
            controls,
            probes: builder.probes,
            granules,
            stage2: stage2_controls,
        }
    }
}

impl Builder<'_> {
    /// The tables of stage 2 of an image of the group `el2-s2` (card Z20 of
    /// phase asahi, E9), as identity: the code and the `RET` page for
    /// reading and execution, the tables of the area for reading and
    /// writing, the pages of the window each with a random descriptor,
    /// the rest of the RAM in blocks for reading, and, in half of the
    /// images, a block beyond the RAM, where an access is an external
    /// abort. Every other IPA has no descriptor. The first level resolves
    /// up to four bits more than one table holds in some images.
    fn stage2_tables(&mut self, layout: Layout) {
        let granule =
            self.profile.granules[self.below(self.profile.granules.len() as u64) as usize];
        // T0SZ and SL0 of each granule: the input size and the first level.
        let shapes: &[(u32, u32)] = match granule {
            12 => &[(25, 1), (24, 1)],
            14 => &[(28, 1), (25, 1), (24, 2)],
            _ => &[(25, 1), (22, 1)],
        };
        let (tsz, sl0) = shapes[self.below(shapes.len() as u64) as usize];
        let input = 64 - tsz;
        let stride = granule - 3;
        let start = if granule == 12 { 2 - sl0 } else { 3 - sl0 };
        let first_bits = input - granule - stride * (3 - start);
        let count = 1u64 << first_bits.saturating_sub(stride);
        let root = self
            .tables
            .concatenated(granule, count)
            .expect("an area with the tables of stage 1 of the code has room");
        let tg0 = match granule {
            12 => 0,
            16 => 1,
            _ => 2,
        };
        // PS: 40 bits, and 48 where the input is wider.
        let ps = if input > 40 { 5 } else { 2 };
        let vtcr = u64::from(tsz) | u64::from(sl0) << 6 | tg0 << 14 | ps << 16 | 1 << 31;
        let plan = Stage2Plan {
            root,
            granule,
            start,
            first_bits,
            vtcr,
            slots_before: 0,
        };
        self.stage2 = Some(plan);
        let page = 1u64 << granule;
        let block = 1u64 << (granule + stride);
        let image = (
            layout.base & !(block - 1),
            (layout.base + 0x40_0000).next_multiple_of(block),
        );
        // The RAM of the machine: 64 MiB at 1 GiB.
        let (ram, ram_end) = (0x4000_0000u64, 0x4400_0000u64);
        let mut at = ram;
        while at < ram_end {
            if (image.0..image.1).contains(&at) {
                at += block;
                continue;
            }
            self.stage2_map(at, 2, at | S2_NORMAL | S2_READ | S2_INNER | S2_AF | 1);
            at += block;
        }
        let mut at = image.0;
        while at < image.1 {
            let code = (layout.base..layout.stub() + STUB_BYTES).contains(&at);
            let window = (layout.window()..layout.window() + WINDOW_BYTES).contains(&at);
            let tables = (layout.tables()..layout.tables() + TABLES_BYTES).contains(&at);
            let descriptor = if code {
                at | S2_NORMAL | S2_READ | S2_INNER | S2_AF | 3
            } else if tables {
                at | S2_NORMAL | S2_READ | S2_WRITE | S2_INNER | S2_AF | S2_XN | 3
            } else if window {
                self.stage2_window_page(layout, at, page)
            } else {
                at | S2_NORMAL | S2_READ | S2_INNER | S2_AF | 3
            };
            if let Some(entry) = self.stage2_map(at, 3, descriptor) {
                self.stage2_pages.insert(at, entry);
            }
            at += page;
        }
        // Beyond the RAM, where the probes find an external abort.
        if self.chance(1, 2) {
            let beyond = (layout.base + 0x0800_0000) & !(block - 1);
            self.stage2_map(
                beyond,
                2,
                beyond | S2_NORMAL | S2_READ | S2_WRITE | S2_AF | 1,
            );
        }
        if let Some(plan) = &mut self.stage2 {
            plan.slots_before = self.tables.next;
        }
    }

    /// Put `descriptor` at `level` of stage 2 for `ipa`. The address of
    /// its entry, `None` where the area has no room.
    fn stage2_map(&mut self, ipa: u64, level: u32, descriptor: u64) -> Option<u64> {
        let plan = self.stage2?;
        let entries = self.tables.path_from(
            plan.root,
            plan.granule,
            (plan.start, plan.first_bits),
            ipa,
            level,
        )?;
        let leaf = *entries.last()?;
        self.tables.set(leaf, descriptor);
        Some(leaf)
    }

    /// A random descriptor of stage 2 for a page of the window: mostly for
    /// reading and writing, some for reading alone, without either, without
    /// the access flag, invalid, Device memory, or another page of the
    /// window.
    fn stage2_window_page(&mut self, layout: Layout, at: u64, page: u64) -> u64 {
        let normal = S2_NORMAL | S2_INNER | S2_AF | 3;
        match self.below(32) {
            0..=19 => at | normal | S2_READ | S2_WRITE,
            20..=22 => at | normal | S2_READ,
            23 => at | normal,
            24 => at | S2_NORMAL | S2_INNER | S2_READ | S2_WRITE | 3,
            25 => 0,
            26 => at | normal | S2_READ | S2_WRITE | S2_XN,
            // Device-nGnRnE or Device-nGnRE.
            27 | 28 => at | self.below(2) << 2 | S2_AF | S2_READ | S2_WRITE | 3,
            // Normal Non-cacheable or Write-Through.
            29 => {
                at | [0b0101u64, 0b1010][self.below(2) as usize] << 2
                    | S2_AF
                    | S2_READ
                    | S2_WRITE
                    | 3
            }
            // Another page of the window.
            _ => {
                let pages = WINDOW_BYTES / page;
                (layout.window() + self.below(pages) * page) | normal | S2_READ | S2_WRITE
            }
        }
    }

    /// What the prelude of an image of the group `el2-s2` writes at EL2:
    /// VTCR_EL2 with random walk attributes, VTTBR_EL2 with a random VMID,
    /// HCR_EL2 with stage 2 on and random traps, and CNTHCTL_EL2. Some
    /// tables of the probes lose their descriptor of stage 2, or its read,
    /// or its access flag, or are Device memory there, so that the walk of
    /// stage 1 takes a fault of stage 2 (S1PTW); the tables of the code
    /// keep theirs.
    fn stage2_controls(&mut self, layout: Layout) -> Stage2Controls {
        let plan = self.stage2.expect("the tables of stage 2 are made");
        let vtcr = plan.vtcr | self.below(64) << 8;
        let vttbr = plan.root | self.below(256) << 48;
        let mut hcr = E2H | RW | crate::sysreg::HCR_VM;
        use crate::sysreg::*;
        // No TTLB: a stream invalidates what it changes, and with its TLBI
        // trapped the two TLBs keep different entries, which is no
        // difference of the architecture (the lockstep of card Z20 found
        // it). `tests/stage2.rs` checks the trap.
        for (bit, one_in) in [
            (HCR_PTW, 4),
            (HCR_FB, 4),
            (HCR_TSC, 6),
            (HCR_TID1, 6),
            (HCR_TID2, 6),
            (HCR_TID3, 6),
            (HCR_TACR, 6),
            (HCR_TSW, 6),
            (HCR_TPCP, 6),
            (HCR_TPU, 6),
            (HCR_TDZ, 6),
            (HCR_TVM, 12),
            (HCR_TRVM, 12),
        ] {
            if self.chance(1, one_in) {
                hcr |= bit;
            }
        }
        // A virtual IRQ or FIQ, which the stream takes where it unmasks it.
        if self.chance(1, 8) {
            hcr |= HCR_IMO | HCR_VI;
        }
        if self.chance(1, 8) {
            hcr |= HCR_FMO | HCR_VF;
        }
        let cnthctl = if self.chance(1, 6) { 0 } else { 0xc00 } | self.below(4);
        // The slots of the probes' tables: those after the tables of stage
        // 2, and those before them that no descriptor of the code is in.
        let mut slot = layout.tables();
        while slot < layout.tables() + TABLES_BYTES {
            let probe_only = slot >= plan.slots_before
                && !self
                    .protected
                    .iter()
                    .any(|entry| (slot..slot + SLOT_BYTES).contains(entry));
            if probe_only && self.chance(1, 4) {
                let page = 1u64 << plan.granule;
                let kind = self.below(4);
                let mut at = slot;
                while at < slot + SLOT_BYTES {
                    if let Some(entry) = self.stage2_pages.get(&at).copied() {
                        let descriptor = match kind {
                            0 => 0,
                            1 => at | S2_NORMAL | S2_INNER | S2_AF | 3,
                            2 => at | S2_NORMAL | S2_INNER | S2_READ | S2_WRITE | 3,
                            _ => at | S2_AF | S2_READ | S2_WRITE | 3,
                        };
                        self.tables.set(entry, descriptor);
                    }
                    at += page;
                }
            }
            slot += SLOT_BYTES;
        }
        Stage2Controls {
            vtcr,
            vttbr,
            hcr,
            cnthctl,
            granule: plan.granule,
        }
    }

    /// The argument of a `TLBI` by range without its ASID (N11): a range
    /// that starts at the page of `va` in the granule of `granule` (by its
    /// shift, 0: any of the three), of 2 to 8 pages at scale 0 most of the
    /// time, at another scale or with another TTL sometimes.
    fn range_argument(&mut self, va: u64, granule: u32) -> u64 {
        let shift = match granule {
            0 => [12, 14, 16][self.below(3) as usize],
            other => other,
        };
        let tg = match shift {
            12 => 1,
            14 => 2,
            _ => 3,
        };
        let (scale, num) = if self.chance(3, 4) {
            (0, self.below(4))
        } else {
            (self.below(4), self.below(32))
        };
        tg << 46 | scale << 44 | num << 39 | (va >> shift) & ((1 << 37) - 1)
    }

    /// An address of a probe, or beside one: mostly at its start or near
    /// its end, where an access crosses into the next page.
    fn address(&mut self) -> u64 {
        if self.probes.is_empty() || self.chance(1, 24) {
            return self.generator.rng.next_u64();
        }
        let index = self.below(self.probes.len() as u64) as usize;
        let probe = self.probes[index];
        let offset = match self.below(8) {
            0..=2 => 0,
            3 => self.below(probe.span.min(1 << 16)) & !7,
            4 | 5 => probe.span - 1 - self.below(16),
            6 => probe.span - 8 * (1 + self.below(4)),
            _ => self.below(probe.span),
        };
        // A block larger than the window maps the RAM around the image, and
        // its first bytes are where QEMU writes its device tree again at
        // every reset, with other seeds in it, while our copy of that RAM
        // is from the first reset: no access there (the lockstep of card Y6
        // found an `LD4R` of it against `neoverse-n1`).
        let offset = if probe.span > WINDOW_BYTES && offset < super::window::LOW {
            offset + super::window::LOW
        } else {
            offset
        };
        let mut va = probe.va.wrapping_add(offset);
        // A tag in the top byte, which the regime ignores or does not.
        if self.chance(1, 10) {
            va ^= self.below(256) << 56;
        }
        va
    }

    /// Append one item of the stream at the address `at`.
    fn item(&mut self, words: &mut Vec<u32>, at: u64, roots: [u64; 2], enabled: &mut bool) {
        let image = (self.layout.base + VECTORS_BYTES, CODE_BYTES - VECTORS_BYTES);
        match self.below(100) {
            // A load or a store at a probe.
            0..=33 => {
                let va = self.address();
                words.extend(asm::load(0, va));
                if self.chance(2, 3) {
                    let (mut word, _) = ACCESSES[self.below(ACCESSES.len() as u64) as usize];
                    // With `strict` there is no exclusive access: a later
                    // CPU does not fault one that is not aligned.
                    if self.profile.strict && word >> 24 == 0xc8 {
                        word = ACCESSES[0].0;
                    }
                    words.push(word);
                    // An exclusive load has its store behind it.
                    if word == 0xc85f_7c01 && self.chance(3, 4) {
                        words.push(0xc802_7c01);
                    }
                    return;
                }
                // Any record of the group, with X0 as its base.
                let format =
                    LOAD_STORE_FORMATS[self.below(LOAD_STORE_FORMATS.len() as u64) as usize];
                let records = records_of(format);
                let record = records[self.below(records.len() as u64) as usize];
                let (word, _) = self.generator.instruction(record, at, image);
                let word = crate::with_field(record, "rn", word, 0).unwrap_or(word);
                let exclusive = matches!(
                    format,
                    FormatClass::LoadExclusive
                        | FormatClass::StoreExclusive
                        | FormatClass::LoadExclusivePair
                        | FormatClass::StoreExclusivePair
                        | FormatClass::LoadAcquire
                        | FormatClass::StoreRelease
                );
                let usable = decode(word)
                    .is_some_and(|decoded| decoded.record == record && !unpredictable(&decoded));
                // With LSE2 both sides fault an ordered load or store that is
                // not aligned the same way (N10, card Y6).
                let ordered =
                    matches!(format, FormatClass::LoadAcquire | FormatClass::StoreRelease);
                let lse2 = self.profile.extensions.contains(Extensions::LSE2) && ordered;
                if usable && !(self.profile.strict && exclusive && !lse2) {
                    words.push(word);
                }
            }
            // A call through the probe of the `RET` page, or to an address
            // that nothing maps.
            34..=41 => {
                let stub = self.probes.iter().copied().find(|probe| probe.stub);
                let va = match stub {
                    Some(probe) if !self.chance(1, 5) => {
                        let mut va = probe.va + 4 * self.below(probe.span.min(STUB_BYTES) / 4);
                        // A tag in the top byte, which the regime ignores
                        // for a branch or does not.
                        if self.chance(1, 8) {
                            va ^= self.below(256) << 56;
                        }
                        va
                    }
                    _ => self.generator.rng.next_u64() & !3,
                };
                if self.profile.extensions.contains(Extensions::BTI) {
                    self.indirect_branch(words, va);
                } else {
                    words.extend(asm::load(16, va));
                    words.push(asm::blr(16));
                }
            }
            // An address translation instruction.
            42..=49 => {
                let va = self.address();
                words.extend(asm::load(1, va));
                let operation = if self.at_el2() && self.chance(1, 4) {
                    // AT S1E2R and S1E2W (card Z4 of phase asahi).
                    0x23c0 + self.below(2) as u16
                } else if self.profile.extensions.contains(Extensions::PAN2) && self.chance(1, 3) {
                    AT_PAN[self.below(2) as usize]
                } else {
                    op::AT_S1E1R + self.below(4) as u16
                };
                words.push(asm::sys(operation, 1));
                words.push(asm::mrs(2, reg::PAR_EL1));
            }
            // A cache operation, and DC ZVA most of all.
            50..=55 => {
                let va = self.address();
                words.extend(asm::load(0, va));
                let extensions = self.profile.extensions;
                let operation = if self.chance(1, 2) {
                    op::DC_ZVA
                } else if extensions.contains(Extensions::DPB) && self.chance(1, 3) {
                    let persist = if extensions.contains(Extensions::DPB2) {
                        2
                    } else {
                        1
                    };
                    CACHE_PERSIST[self.below(persist) as usize]
                } else {
                    CACHE_BY_ADDRESS[self.below(CACHE_BY_ADDRESS.len() as u64) as usize]
                };
                words.push(asm::sys(operation, 0));
            }
            56 | 57 => {
                if self.profile.extensions.contains(Extensions::SPECRES) && self.chance(1, 3) {
                    // The context of `CFP`, `DVP` and `CPP`: any value.
                    let operation = SPECRES_OPS[self.below(3) as usize];
                    words.push(asm::sys(operation, self.below(31) as u32));
                    return;
                }
                let operation = CACHE_OTHER[self.below(CACHE_OTHER.len() as u64) as usize];
                let rt = if operation & 7 == 0 {
                    31
                } else {
                    self.below(31) as u32
                };
                words.push(asm::sys(operation, rt));
            }
            // A TLBI of the regime. It only drops translations.
            58..=62 => {
                let va = self.address();
                let extensions = self.profile.extensions;
                if self.at_el2() && self.chance(1, 3) {
                    // VAE2, VALE2 and ALLE2, here and on every CPU (card Z4
                    // of phase asahi): with E2H the regime EL2&0 has ASIDs.
                    let argument =
                        (va >> 12) & ((1 << 44) - 1) | self.generator.rng.next_u64() << 48;
                    words.extend(asm::load(1, argument));
                    let crm = [3u16, 7][self.below(2) as usize];
                    let op2 = [0u16, 1, 5][self.below(3) as usize];
                    let rt = if op2 == 0 { 31 } else { 1 };
                    words.push(asm::sys(4 << 11 | 8 << 7 | crm << 3 | op2, rt));
                    words.push(asm::ISB);
                    return;
                }
                if extensions.contains(Extensions::TLBI_RANGE) && self.chance(1, 3) {
                    // A range form (N11): CRm 6, 2 or 5, op2 1, 3, 5 or 7.
                    let argument = self.range_argument(va, 0) | self.generator.rng.next_u64() << 48;
                    words.extend(asm::load(1, argument));
                    let crm = [6, 2, 5][self.below(3) as usize];
                    let op2 = 1 + 2 * self.below(4) as u16;
                    words.push(asm::sys(8 << 7 | crm << 3 | op2, 1));
                    return;
                }
                let argument = (va >> 12) & ((1 << 44) - 1) | self.generator.rng.next_u64() << 48;
                words.extend(asm::load(1, argument));
                let op2 = TLBI_OP2[self.below(TLBI_OP2.len() as u64) as usize];
                let crm = match self.below(if extensions.contains(Extensions::TLBI_OS) {
                    3
                } else {
                    2
                }) {
                    0 => 7,
                    1 => 3,
                    _ => 1,
                };
                let rt = if op2 == 0 { 31 } else { 1 };
                words.push(asm::sys(8 << 7 | crm << 3 | op2, rt));
            }
            // Any `SYS` or `SYSL`: both sides have the operation, or neither.
            63..=65 if !self.profile.strict => {
                let encoding = self.below(1 << 14) as u16;
                // A TLBI of another kind may exist on one side only in a
                // way that shows later. It is left to the directed tests.
                let word = asm::sys(encoding, self.below(32) as u32) | (self.below(2) as u32) << 21;
                words.push(word);
            }
            // A new descriptor for a probe, and the TLBI that names every
            // ASID.
            66..=73 if !self.probes.is_empty() => {
                let index = self.below(self.probes.len() as u64) as usize;
                let probe = self.probes[index];
                // The probe of the `RET` page stays the one that maps it.
                let (descriptor, _) = self.leaf(probe.level, probe.granule, Some(probe.stub));
                words.extend(asm::load(0, probe.entry));
                words.extend(asm::load(1, descriptor));
                words.push(0xf900_0001); // str x1, [x0]
                if self.chance(1, 2) {
                    words.push(asm::sys(op::TLBI_VMALLE1, 31));
                } else if self.profile.extensions.contains(Extensions::TLBI_RANGE)
                    && self.chance(1, 2)
                {
                    // A range of every ASID that holds the probe's address
                    // (N11): RVAAE1 or RVAALE1, on this CPU, the Inner or
                    // the Outer Shareable domain. A range that misses it
                    // leaves our TLB with the old descriptor.
                    words.extend(asm::load(1, self.range_argument(probe.va, probe.granule)));
                    let crm = [6, 2, 5][self.below(3) as usize];
                    let op2 = if self.chance(1, 2) { 3 } else { 7 };
                    words.push(asm::sys(8 << 7 | crm << 3 | op2, 1));
                } else {
                    words.extend(asm::load(1, (probe.va >> 12) & ((1 << 44) - 1)));
                    let operation = if self.chance(1, 2) {
                        op::TLBI_VAAE1
                    } else {
                        op::TLBI_VAALE1
                    };
                    words.push(asm::sys(operation, 1));
                }
                words.push(asm::ISB);
            }
            // To EL0 or to EL1, with a saved state that the stream makes. It
            // is a state that exists: after a return to one that does not,
            // every instruction takes an exception, also those that load
            // the value of a control register, and the handler leaves
            // other bits in that register. The streams of card C6 make
            // those returns.
            74..=78 => {
                let flags = self.below(16) << 28 | self.below(16) << 6;
                // At EL2 the other level is EL2 itself: EL1 is no level
                // that EL2 returns to while TGE is set.
                let modes = if self.at_el2() {
                    [0b00000, 0b00000, 0b00000, 0b01001, 0b01000]
                } else {
                    [0b00000, 0b00000, 0b00000, 0b00101, 0b00100]
                };
                let saved = flags | modes[self.below(5) as usize];
                words.extend(asm::load(16, saved));
                words.push(asm::msr(reg::SPSR_EL1, 16));
                let here = at + 4 * 5;
                let adr = self.generator.adr(16, here, here + 12);
                words.push(adr.unwrap_or(asm::NOP));
                words.push(asm::msr(reg::ELR_EL1, 16));
                words.push(asm::ERET);
            }
            // Back to EL1. From EL1 the call skips one instruction.
            79..=83 => {
                words.push(asm::svc(EXIT_CALL));
                words.push(asm::NOP);
            }
            // A control register, and the TLBI that drops everything.
            84..=89 => {
                let (register, value) = match self.below(8) {
                    0 | 1 => {
                        let half = self.below(2) as usize;
                        let asid = self.generator.rng.next_u64() << 48;
                        ([reg::TTBR0_EL1, reg::TTBR1_EL1][half], roots[half] | asid)
                    }
                    2 => (reg::MAIR_EL1, self.mair()),
                    // The MMU off, one time in three, and on again the next
                    // time.
                    // With `strict` it stays on: what an address that is
                    // wider than a physical address does while the MMU is
                    // off depends on the CPU.
                    _ => {
                        *enabled = !*enabled || self.profile.strict || !self.chance(1, 3);
                        (reg::SCTLR_EL1, self.sctlr(*enabled))
                    }
                };
                words.extend(asm::load(16, value));
                words.push(asm::msr(register, 16));
                words.push(asm::sys(op::TLBI_VMALLE1, 31));
                words.push(asm::ISB);
            }
            // PSTATE.PAN or UAO (card Y6), where the profile has them.
            90 | 91 if self.pstate_write(words).is_some() => {}
            // An instruction of the integer groups, between the others.
            _ => {
                let formats = [IMMEDIATE_FORMATS.as_slice(), REGISTER_FORMATS.as_slice()].concat();
                let format = formats[self.below(formats.len() as u64) as usize];
                let records = records_of(format);
                let record = records[self.below(records.len() as u64) as usize];
                let (word, _) = self.generator.instruction(record, at, image);
                words.push(word);
            }
        }
    }
}

/// The format classes that a stream with the MMU on is counted by.
pub const STREAM_FORMATS: [FormatClass; 2] = [FormatClass::SystemXtI, FormatClass::SystemLXtI];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exception::{Cause, Exception};
    use crate::exec::{Cpu, Stop};
    use crate::state::State;
    use crate::sysreg::{self, QEMU_CORTEX_A53};
    use vmlab_hv_tcg::{FlatMemory, Memory};

    const RAM: u64 = 0x4000_0000;
    const LAYOUT: Layout = Layout {
        base: RAM + 0x0200_0000,
    };

    #[test]
    fn the_vector_table_is_sixteen_entries_of_code() {
        let table = vector_table(0x3c5, true);
        assert_eq!(table.len() as u64 * 4, VECTORS_BYTES);
        // Without the saved state no handler reads SPSR_EL1, and the exit
        // call still writes it.
        let plain = vector_table(0x3c5, false);
        assert!(!plain.contains(&asm::mrs(16, reg::SPSR_EL1)));
        assert_eq!(
            plain
                .iter()
                .filter(|word| **word == asm::msr(reg::SPSR_EL1, 16))
                .count(),
            1
        );
        assert_eq!(plain[8 * 32 + 6], asm::msr(reg::SPSR_EL1, 16));
        for word in &table {
            assert!(decode(*word).is_some(), "{word:08x}");
        }
        // The branch over the return to X30 lands on the skip.
        assert_eq!(table[4], asm::cbnz(17, 6));
        assert_eq!(table[10], asm::mrs(16, reg::SPSR_EL1));
        assert_eq!(table[8 * 32 + 8 + 4], asm::cbnz(17, 6));
    }

    /// Run streams on our interpreter alone: the MMU goes on, the stream
    /// reaches its probes at both levels, and every kind of fault is taken.
    /// Card Y6: the streams against `max` name every system feature of
    /// `vmlab-v8.5`, and those against `cortex-a53` none.
    #[test]
    fn the_streams_of_a_later_leader_name_the_system_features_of_the_model() {
        use crate::oracle::lead::Lead;
        let names = |profile: Profile| {
            let mut seen = BTreeSet::new();
            for seed in 0..40 {
                let mut generator = Generator::new(seed);
                let image = generator.translated_image(LAYOUT, profile, 300);
                let tcr = image.controls.tcr;
                let sctlr = image.controls.sctlr;
                for (name, bit) in [("HPD", tcr & (3 << 41)), ("E0PD", tcr & (3 << 55))] {
                    if bit != 0 {
                        seen.insert(name);
                    }
                }
                if sctlr & SCTLR_SPAN == 0 {
                    seen.insert("SPAN clear");
                }
                if sctlr & SCTLR_NAA != 0 {
                    seen.insert("nAA");
                }
                let code = &image.memory[0].1;
                for word in code
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|bytes| u32::from_le_bytes(*bytes))
                {
                    let operation = (word >> 5) & 0x3fff;
                    let sys = word & 0xfff8_0000 == 0xd508_0000;
                    let name = match word & 0xffff_f0ff {
                        0xd500_409f => "MSR PAN",
                        0xd500_407f => "MSR UAO",
                        _ if sys && AT_PAN.contains(&(operation as u16)) => "AT S1E1xP",
                        _ if sys && CACHE_PERSIST.contains(&(operation as u16)) => "DC CVAP",
                        _ if sys && SPECRES_OPS.contains(&(operation as u16)) => "SPECRES",
                        _ if sys && operation >> 7 == 8 && (operation >> 3) & 15 == 1 => "TLBI OS",
                        _ if sys
                            && operation >> 7 == 8
                            && matches!((operation >> 3) & 15, 2 | 5 | 6) =>
                        {
                            "TLBI range"
                        }
                        _ if word & 0x3f20_7c00 == 0x0800_7c00 && word & (1 << 23) != 0 => {
                            "LDAR STLR"
                        }
                        _ => continue,
                    };
                    seen.insert(name);
                }
            }
            seen
        };
        let all = BTreeSet::from([
            "HPD",
            "E0PD",
            "SPAN clear",
            "nAA",
            "MSR PAN",
            "MSR UAO",
            "AT S1E1xP",
            "DC CVAP",
            "SPECRES",
            "TLBI OS",
            "TLBI range",
            "LDAR STLR",
        ]);
        assert_eq!(names(Lead::Max.profile()), all);
        // `cortex-a53` gets none of the bits and writes that only the
        // profile asks for. Its random `SYS` words and reserved TCR bits
        // name the others now and then, as before.
        let plain = names(CORTEX_A53);
        for name in ["SPAN clear", "nAA", "MSR PAN", "MSR UAO"] {
            assert!(!plain.contains(name), "{name}");
        }
    }

    #[test]
    fn the_streams_of_max_bti_have_guarded_pages_landing_pads_and_every_branch() {
        use crate::oracle::lead::Lead;
        let kinds = |profile: Profile| {
            let mut seen = BTreeSet::new();
            for seed in 0..40 {
                let mut generator = Generator::new(seed);
                let image = generator.translated_image(LAYOUT, profile, 300);
                if image.controls.sctlr & (3 << 35) != 0 {
                    seen.insert("BT0 or BT1".to_string());
                }
                let words = |bytes: &[u8]| {
                    bytes
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|bytes| u32::from_le_bytes(*bytes))
                        .collect::<Vec<_>>()
                };
                for (at, bytes) in &image.memory {
                    if *at == LAYOUT.stub() {
                        let pads = words(bytes)
                            .iter()
                            .filter(|word| **word != asm::RET)
                            .count();
                        if pads > 0 {
                            seen.insert("landing pads".into());
                        }
                    } else if *at >= LAYOUT.tables() {
                        // A page or block descriptor with GP.
                        if words(bytes)
                            .chunks(2)
                            .any(|pair| pair[0] & 1 == 1 && pair[1] & (1 << 18) != 0)
                        {
                            seen.insert("GP".into());
                        }
                    }
                }
                for word in words(&image.memory[0].1) {
                    let rn = (word >> 5) & 31;
                    let kind = match word & 0xffff_fc1f {
                        0xd61f_0000 => "BR",
                        0xd63f_0000 => "BLR",
                        _ => continue,
                    };
                    let register = if rn == 16 || rn == 17 {
                        "X16 X17"
                    } else {
                        "other"
                    };
                    seen.insert(format!("{kind} {register}"));
                }
            }
            seen
        };
        let bti = kinds(Lead::MaxBti.profile());
        for kind in [
            "BT0 or BT1",
            "landing pads",
            "GP",
            "BR X16 X17",
            "BR other",
            "BLR X16 X17",
            "BLR other",
        ] {
            assert!(bti.contains(kind), "{kind}: {bti:?}");
        }
        // `max` keeps its streams: `BLR X16` into a page of `RET`.
        let max = kinds(Lead::Max.profile());
        assert!(
            !max.contains("landing pads") && !max.contains("BR other"),
            "{max:?}"
        );
        assert!(!max.contains("BT0 or BT1"), "{max:?}");
    }

    #[test]
    fn a_stream_runs_on_our_interpreter_with_the_mmu_on() {
        let mut kinds = std::collections::BTreeMap::new();
        let (mut on, mut user, mut stores, mut entries) = (0u64, 0u64, 0u64, 0usize);
        for seed in 0..24 {
            let mut generator = Generator::new(seed);
            let image = generator.translated_image(LAYOUT, CORTEX_A53, 300);
            assert!(!image.probes.is_empty());
            let mut memory = FlatMemory::new(RAM, vec![0u8; 64 << 20]);
            for (address, bytes) in &image.memory {
                memory.write(*address, bytes).unwrap();
            }
            let mut cpu = Cpu::new(memory, State::reset_as(image.start, &QEMU_CORTEX_A53));
            cpu.log_accesses(true);
            for _ in 0..4000 {
                match cpu.step() {
                    Ok(()) => {}
                    Err(Stop::Hypercall { pc, .. }) => cpu.refuse_hypercall(pc),
                    Err(stop) => panic!("seed {seed}: {stop:?} at {:#x}", cpu.state.pc()),
                }
                let sctlr = cpu.state.system.regs[sysreg::reg::SCTLR_EL1];
                on += sctlr & 1;
                user += u64::from(cpu.state.context.el == 0);
                stores += cpu
                    .take_accesses()
                    .iter()
                    .filter(|access| access.write)
                    .count() as u64;
                entries = entries.max(cpu.tlb_entries());
                if let Some(taken) = cpu.taken
                    && let Cause::Exception(exception) = taken.cause
                {
                    let kind = match exception {
                        Exception::DataAbort { status, .. } => 0x100 | u32::from(status),
                        Exception::InstructionAbort(status) => 0x200 | u32::from(status),
                        _ => 0,
                    };
                    *kinds.entry(kind).or_insert(0u64) += 1;
                }
            }
        }
        assert!(on > 40_000, "{on}");
        assert!(user > 2_000, "{user}");
        assert!(stores > 150, "{stores}");
        assert!(entries > 4, "{entries}");
        // Data aborts: translation, access flag and permission faults of
        // level 3, an alignment fault and an external abort. Instruction
        // aborts: a translation and a permission fault.
        for kind in [0x107, 0x10b, 0x10f, 0x121, 0x110, 0x207, 0x20f] {
            assert!(kinds.contains_key(&kind), "{kind:#x}: {kinds:x?}");
        }
    }

    #[test]
    fn the_walk_test_keeps_to_its_granules_and_to_armv8_0() {
        for seed in 0..40 {
            let mut generator = Generator::new(seed);
            let image = generator.translated_image(LAYOUT, MAX_WALK, 200);
            assert!(
                image
                    .granules
                    .iter()
                    .all(|granule| [14, 16].contains(granule))
            );
            let tcr = image.controls.tcr;
            // No bit above TBI1, sizes inside 16 to 39, and an output size
            // of at most 48 bits.
            assert_eq!(tcr >> 39, 0);
            assert!((16..=39).contains(&(tcr & 0x3f)) && (16..=39).contains(&(tcr >> 16 & 0x3f)));
            assert!(tcr >> 32 & 7 <= 5);
            // No word of the stream is an exclusive access.
            let code = &image.memory[0].1;
            for word in code.as_chunks::<4>().0 {
                let word = u32::from_le_bytes(*word);
                assert_ne!(word & 0x3f00_0000, 0x0800_0000, "{word:08x}");
            }
        }
    }
}
