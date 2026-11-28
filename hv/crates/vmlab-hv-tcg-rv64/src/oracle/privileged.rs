//! The streams of the privileged group (DESIGN.md O1, step 5, card C4):
//! M, S and U, the CSRs, the traps with random delegation, interrupts that
//! the stream raises on both sides at the same step (through the CLINT and
//! the simple interrupt generator of the model's platform, `Platform`),
//! random PMP entries, and random page tables of Sv39 and Sv48, with
//! `mret`, `sret`, `wfi`, `sfence.vma`, `ecall`, `ebreak`, and loads,
//! stores and AMOs under translation, across pages.
//!
//! A stream is a chain of items. Each item has a setup in M-mode (no
//! translation) that writes the configuration (`mtvec` at the setup of the
//! next item, `stvec`, `satp`, PMP, the delegations, `mie`, `mip`, the
//! timer, the interrupt generator, `mstatus`) and leaves with `mret` into
//! its body, in M, S or U. Every way out of a body leads to the next setup:
//! a trap into M is taken at it (`mtvec`, vectored or not); a trap into S
//! reaches the stub at `stvec` (which a body moves only inside the stub), a
//! run of `ebreak` that never delegates
//! (`medeleg` keeps the breakpoint and the fetch faults in M); `mepc` and
//! `sepc` hold the body, the stub or an address outside the memory map,
//! never a setup, which S or U would run with its stores; and every body
//! ends with `ecall`. A body that waits in `wfi` has the timer armed with MTIE on.
//!
//! What the streams keep away from, because the model would read outside
//! the image or keep a stale translation that this core does not: no access
//! reaches RAM outside the image (the addresses of a body are its windows,
//! or addresses outside every region of the model), the page tables never
//! change, every tree maps the same addresses alike (so a change of `satp`
//! without `sfence.vma` asks nothing of a TLB), a PMP write is followed by
//! `sfence.vma` (the model's TLB keeps translations whose page-table reads
//! PMP refuses after the write, as the architecture allows until the
//! fence), no PMP entry is locked,
//! and the CSRs whose value is an address (`mtvec`, `stvec`, `mepc`,
//! `sepc`, `satp`, `mscratch`) take only the values of the stream, and a
//! body never sets MPP to M or SPP to S, so an `mret` or `sret` back to its
//! start runs it in a lower mode, where it traps.
//!
//! Sources read: none beyond the encodings of L2 that `decode.rs` names.

use super::stream::{Rng, Stream, encode, form, value};
use crate::decode::{self, Mnemonic};
use std::collections::BTreeMap;
use vmlab_hv_lockstep::{Memory, State};

/// The size of the image of a privileged stream.
pub const IMAGE: usize = 128 * 1024;
const BASE: u64 = super::stream::BASE;
/// Where the setups are, from the start of the image.
const SETUPS: u64 = 0;
const SETUPS_END: u64 = 0x6000;
/// The stub of S-mode traps: 32 `ebreak`.
const STUB: u64 = 0x6000;
/// The code of the bodies: four pages, the same virtual and physical
/// address untranslated.
const CODE: u64 = 0x8000;
const CODE_PAGES: u64 = 4;
/// The copies of code pages that a tree maps elsewhere.
const COPIES: u64 = 0xc000;
/// The data pages.
const DATA: u64 = 0xe000;
/// The page tables.
const TABLES: u64 = 0x10000;
const TABLES_END: u64 = 0x1a000;
/// A 2 MiB mapping of the start of the image, and a misaligned one.
const MEGA: u64 = 0x4000_0000;
const MEGA_MISALIGNED: u64 = 0x4020_0000;
/// Addresses outside every region of the model's memory map.
const WILD: &[u64] = &[
    0,
    0x10,
    0x4000_0000 - 8,
    0x1_0000_0000,
    0x0000_8000_0000_0000,
    0xffff_ffff_ffff_f000,
    0x7f_ffff_f000,
];

const ECALL: u32 = 0x0000_0073;
const EBREAK: u32 = 0x0010_0073;
const MRET: u32 = 0x3020_0073;
const SRET: u32 = 0x1020_0073;
const WFI: u32 = 0x1050_0073;
const C_EBREAK: u16 = 0x9002;

/// The PTE flags.
const V: u64 = 1;
const R: u64 = 2;
const W: u64 = 4;
const X: u64 = 8;
const U: u64 = 16;
const G: u64 = 32;
const A: u64 = 64;
const D: u64 = 128;

/// The CSR numbers.
mod n {
    pub const SSTATUS: u16 = 0x100;
    pub const STVEC: u16 = 0x105;
    pub const SEPC: u16 = 0x141;
    pub const SATP: u16 = 0x180;
    pub const MSTATUS: u16 = 0x300;
    pub const MEDELEG: u16 = 0x302;
    pub const MIDELEG: u16 = 0x303;
    pub const MIE: u16 = 0x304;
    pub const MTVEC: u16 = 0x305;
    pub const MSCRATCH: u16 = 0x340;
    pub const MEPC: u16 = 0x341;
    pub const MIP: u16 = 0x344;
    pub const PMPCFG0: u16 = 0x3a0;
    pub const PMPCFG2: u16 = 0x3a2;
    pub const PMPADDR0: u16 = 0x3b0;
    pub const TIME: u16 = 0xc01;
}

/// The CSRs that a body accesses, with their weights: every CSR of the
/// table, the probes of the boots that trap, and numbers that no CSR has.
const BODY_CSRS: &[u16] = &[
    0x001, 0x002, 0x003, 0x100, 0x100, 0x104, 0x105, 0x106, 0x10a, 0x140, 0x140, 0x141, 0x142,
    0x143, 0x144, 0x144, 0x180, 0x180, 0x300, 0x300, 0x300, 0x301, 0x302, 0x303, 0x304, 0x304,
    0x305, 0x306, 0x30a, 0x320, 0x323, 0x33f, 0x340, 0x341, 0x342, 0x343, 0x344, 0x344, 0x3a0,
    0x3a2, 0x3b0, 0x3b7, 0x3bf, 0xb00, 0xb02, 0xb03, 0xb1f, 0xc00, 0xc01, 0xc01, 0xc02, 0xc03,
    0xc1f, 0xf11, 0xf12, 0xf13, 0xf14, 0xf15, 0x10c, 0x14d, 0xda0, 0x30c, 0x321, 0x7a0, 0xfb0,
    0x3c0, 0x3a1, 0x3a4, 0x105, 0x7b0, 0x015, 0x8ff, 0xbc0,
];

/// The forms of the group, whose counts a run must reach.
pub const FORMS: &[&str] = &[
    "csrrw",
    "csrrs",
    "csrrc",
    "csrrwi",
    "csrrsi",
    "csrrci",
    "ecall",
    "ebreak",
    "mret",
    "sret",
    "wfi",
    "sfencevma",
    "c.ebreak",
];

/// A growing piece of code at a known address.
struct Code {
    at: u64,
    bytes: Vec<u8>,
}

impl Code {
    fn new(at: u64) -> Self {
        Self {
            at,
            bytes: Vec::new(),
        }
    }

    /// The address of the next byte.
    fn here(&self) -> u64 {
        self.at + self.bytes.len() as u64
    }

    fn word(&mut self, word: u32) {
        self.bytes.extend(word.to_le_bytes());
    }

    fn half(&mut self, half: u16) {
        self.bytes.extend(half.to_le_bytes());
    }

    fn op(&mut self, m: Mnemonic, rd: u8, rs1: u8, rs2: u8, imm: i64) {
        let word = encode(m, rd, rs1, rs2, imm).unwrap_or_else(|| panic!("{m:?} {imm}"));
        self.word(word);
    }

    /// `rd` = the address `target`, by `auipc` and `addi` from here.
    fn address(&mut self, rd: u8, target: u64) {
        let full = target.wrapping_sub(self.here()) as i64;
        let high = (full + 0x800) >> 12;
        let rest = full - (high << 12);
        self.op(Mnemonic::Auipc, rd, 0, 0, high << 12);
        self.op(Mnemonic::Addi, rd, rd, 0, rest);
    }

    /// `rd` = `value`: a load of the value that follows, which a jump
    /// passes over. Under translation the load needs the page readable.
    fn constant(&mut self, rd: u8, value: u64) {
        self.op(Mnemonic::Auipc, rd, 0, 0, 0);
        self.op(Mnemonic::Ld, rd, rd, 0, 12);
        self.op(Mnemonic::Jal, 0, 0, 0, 12);
        self.bytes.extend(value.to_le_bytes());
    }

    /// A CSR instruction: `funct3` 1 to 3 with a register, 5 to 7 with an
    /// immediate.
    fn csr(&mut self, funct3: u32, csr: u16, source: u8, rd: u8) {
        self.word(
            u32::from(csr) << 20
                | u32::from(source) << 15
                | funct3 << 12
                | u32::from(rd) << 7
                | 0x73,
        );
    }

    fn csrw(&mut self, csr: u16, source: u8) {
        self.csr(1, csr, source, 0);
    }
}

/// One translation of the stream's address space.
#[derive(Clone, Copy, Debug)]
struct Mapping {
    va: u64,
    pa: u64,
    flags: u64,
    /// 0 for a 4 KiB page, 1 for 2 MiB.
    level: u32,
}

/// The page tables: an allocator of pages from `TABLES`.
struct Tables {
    next: u64,
}

impl Tables {
    fn page(&mut self) -> u64 {
        let page = BASE + self.next;
        self.next += 0x1000;
        assert!(self.next <= TABLES_END, "the page tables need more pages");
        page
    }
}

fn read64(image: &[u8], address: u64) -> u64 {
    let at = (address - BASE) as usize;
    u64::from_le_bytes(image[at..at + 8].try_into().expect("8 bytes"))
}

fn write64(image: &mut [u8], address: u64, value: u64) {
    let at = (address - BASE) as usize;
    image[at..at + 8].copy_from_slice(&value.to_le_bytes());
}

/// Put `mapping` into the tree at `root` of `levels` levels.
fn map(image: &mut [u8], tables: &mut Tables, root: u64, levels: u32, mapping: Mapping) {
    let mut table = root;
    for level in (mapping.level + 1..levels).rev() {
        let entry = table + (mapping.va >> (12 + 9 * level) & 0x1ff) * 8;
        let pte = read64(image, entry);
        table = if pte & V != 0 {
            (pte >> 10) << 12
        } else {
            let next = tables.page();
            write64(image, entry, (next >> 12) << 10 | V);
            next
        };
    }
    let entry = table + (mapping.va >> (12 + 9 * mapping.level) & 0x1ff) * 8;
    write64(image, entry, (mapping.pa >> 12) << 10 | mapping.flags);
}

/// What a stream's address space is: its mappings, the two roots, and
/// which code pages are user pages.
struct Space {
    root39: u64,
    root48: u64,
    user_code: [bool; CODE_PAGES as usize],
}

/// Random flags of a data page: readable, sometimes writable or
/// executable, sometimes a user page; rarely without A or D.
fn data_flags(rng: &mut Rng) -> u64 {
    let mut flags = V | R | A | D;
    if rng.below(4) != 0 {
        flags |= W;
    }
    if rng.below(4) == 0 {
        flags |= X;
    }
    if rng.below(3) == 0 {
        flags |= U;
    }
    if rng.below(3) == 0 {
        flags |= G;
    }
    match rng.below(16) {
        0 => flags &= !A,
        1 => flags &= !D,
        // Execute-only: a load needs MXR.
        2 => flags = (flags & !(R | W)) | X,
        _ => {}
    }
    flags
}

/// Build the address space of a stream into `image`.
fn space(rng: &mut Rng, image: &mut [u8]) -> (Space, Vec<(u64, u64)>) {
    let mut mappings = Vec::new();
    let mut copies = Vec::new();
    mappings.push(Mapping {
        va: BASE + STUB,
        pa: BASE + STUB,
        flags: V | R | X | A | G,
        level: 0,
    });
    let mut user_code = [false; CODE_PAGES as usize];
    let mut copy = 0;
    for page in 0..CODE_PAGES {
        let va = BASE + CODE + page * 0x1000;
        user_code[page as usize] = rng.below(2) == 0;
        let mut flags = V | R | W | X | A | D;
        if user_code[page as usize] {
            flags |= U;
        }
        if rng.below(4) == 0 {
            flags |= G;
        }
        match rng.below(20) {
            0 => flags &= !X,
            1 => flags &= !A,
            // Unmapped: a fetch across into it is a page fault of the
            // second half.
            2 if page > 0 => continue,
            _ => {}
        }
        // Two pages may live at another physical page, which holds a copy.
        let pa = if copy < 2 && rng.below(2) == 0 {
            let pa = BASE + COPIES + copy * 0x1000;
            copy += 1;
            copies.push((va, pa));
            pa
        } else {
            va
        };
        mappings.push(Mapping {
            va,
            pa,
            flags,
            level: 0,
        });
    }
    // The two data pages, mapped in either order, one sometimes not at all.
    let swap = rng.below(2) == 0;
    for page in 0..2u64 {
        if page == 1 && rng.below(6) == 0 {
            continue;
        }
        let target = if swap { 1 - page } else { page };
        mappings.push(Mapping {
            va: BASE + DATA + page * 0x1000,
            pa: BASE + DATA + target * 0x1000,
            flags: data_flags(rng),
            level: 0,
        });
    }
    let mega_flags = V | R | W | A | D | if rng.below(2) == 0 { U } else { 0 };
    mappings.push(Mapping {
        va: MEGA,
        pa: BASE,
        flags: mega_flags,
        level: 1,
    });
    mappings.push(Mapping {
        va: MEGA_MISALIGNED,
        pa: BASE + 0x1000,
        flags: V | R | W | A | D,
        level: 1,
    });
    let mut tables = Tables { next: TABLES };
    let root39 = tables.page();
    let root48 = tables.page();
    for mapping in &mappings {
        map(image, &mut tables, root39, 3, *mapping);
        map(image, &mut tables, root48, 4, *mapping);
    }
    (
        Space {
            root39,
            root48,
            user_code,
        },
        copies,
    )
}

/// A value of `satp`: one of the two trees with an ASID, Bare, or a mode
/// that the hart refuses (Sv57, Sv32), which leaves `satp` as it was.
fn satp(rng: &mut Rng, space: &Space) -> u64 {
    let asid = rng.pick(&[0u64, 1, 2, 0xffff, 0x1234]);
    match rng.below(10) {
        0..=3 => 8 << 60 | asid << 44 | space.root39 >> 12,
        4..=7 => 9 << 60 | asid << 44 | space.root48 >> 12,
        8 => asid << 44,
        _ => rng.pick(&[10u64, 1]) << 60 | space.root39 >> 12,
    }
}

/// A PMP configuration byte without the lock bit.
fn pmp_cfg(rng: &mut Rng) -> u8 {
    let rights = rng.pick(&[7u8, 7, 7, 5, 3, 1, 4, 0, 2]);
    let mode = rng.below(4) as u8;
    mode << 3 | rights
}

/// A PMP address that names a region of the image, a part of a page, or
/// everything.
fn pmp_addr(rng: &mut Rng) -> u64 {
    let region = |base: u64, size: u64| (BASE + base) >> 2 | (size >> 3).saturating_sub(1);
    match rng.below(9) {
        0 => region(CODE, 0x4000),
        1 => region(DATA, 0x2000),
        2 => region(TABLES, 0x8000),
        3 => region(STUB, 0x1000),
        4 => region(0, 0x20000),
        5 => (BASE + DATA + 8 * rng.below(512)) >> 2,
        6 => (BASE + CODE + 0x1000 * rng.below(4) + 0x800) >> 2,
        7 => (1 << 54) - 1,
        _ => value(rng) & ((1 << 54) - 1),
    }
}

/// The value of `mstatus` that a setup writes before its `mret`: the
/// mode of the body in MPP, MIE clear.
fn mstatus(rng: &mut Rng, mode: u64) -> u64 {
    let mut value = mode << 11;
    for (bit, odds) in [
        (1u64 << 1, 2), // SIE
        (1 << 5, 2),    // SPIE
        (1 << 7, 2),    // MPIE
        (1 << 8, 2),    // SPP
        (1 << 18, 2),   // SUM
        (1 << 19, 3),   // MXR
        (1 << 20, 8),   // TVM
        (1 << 21, 6),   // TW
        (1 << 22, 6),   // TSR
        (1 << 13, 3),   // FS
        (1 << 14, 3),   // FS
    ] {
        if rng.below(odds) == 0 {
            value |= bit;
        }
    }
    // MPRV for an M-mode body: its loads and stores take the translation
    // of the MPP that its own writes of `mstatus` leave.
    if rng.below(4) == 0 && mode == 3 {
        value |= 1 << 17;
    }
    value
}

/// What one body holds.
#[derive(Clone, Copy)]
struct Body {
    va: u64,
    mode: u64,
    waits: bool,
}

/// Write the setup of an item at `code`: `next` is the address of the
/// setup that follows, `body` the body it leaves to.
fn setup(code: &mut Code, rng: &mut Rng, space: &Space, next: u64, body: Body, last: bool) {
    let t0 = 5;
    let t1 = 6;
    // The vector of `mtvec`: every entry jumps to the setup.
    let start = code.here();
    for i in 0..16u64 {
        let offset = (start + 64 - (start + 4 * i)) as i64;
        code.op(Mnemonic::Jal, 0, 0, 0, offset);
    }
    // MIE and MPRV clear: no interrupt, and loads and stores untranslated.
    code.csr(7, n::MSTATUS, 8, 0);
    code.op(Mnemonic::Lui, t0, 0, 0, 0x20000);
    code.csr(3, n::MSTATUS, t0, 0);
    // The next setup takes every trap into M, vectored or not; the last
    // item's goes to the end, direct.
    let mode = if last { 0 } else { rng.pick(&[0u64, 1, 1, 2]) };
    code.address(t0, next);
    if mode != 0 {
        code.op(Mnemonic::Ori, t0, t0, 0, mode as i64);
    }
    code.csrw(n::MTVEC, t0);
    if rng.below(3) == 0 {
        code.address(t0, BASE + STUB);
        let mode = rng.pick(&[0i64, 1, 3]);
        if mode != 0 {
            code.op(Mnemonic::Ori, t0, t0, 0, mode);
        }
        code.csrw(n::STVEC, t0);
    }
    // A change of `satp` is followed by `sfence.vma`: the model's TLB keeps
    // the translations of the old tree, whose tables PMP may allow where
    // it refuses the new tree's.
    if rng.below(3) == 0 {
        code.constant(t0, satp(rng, space));
        code.csrw(n::SATP, t0);
        code.word(0x1200_0073); // sfence.vma x0, x0
    } else if rng.below(8) == 0 {
        code.word(0x1200_0073);
    }
    if rng.below(4) == 0 && rng.below(2) == 0 {
        // Open: entry 0 gives S and U everything, the others are off.
        code.constant(t0, (1 << 54) - 1);
        code.csrw(n::PMPADDR0, t0);
        code.constant(t0, 0x1f);
        code.csrw(n::PMPCFG0, t0);
        code.csrw(n::PMPCFG2, 0);
        code.word(0x1200_0073);
    } else if rng.below(6) == 0 {
        for _ in 0..1 + rng.below(4) {
            let entry = rng.below(16) as u16;
            code.constant(t0, pmp_addr(rng));
            code.csrw(n::PMPADDR0 + entry, t0);
        }
        let cfg0: u64 = (0..8).fold(0, |v, i| v | u64::from(pmp_cfg(rng)) << (8 * i));
        let mut cfg2: u64 = (0..8).fold(0, |v, i| v | u64::from(pmp_cfg(rng)) << (8 * i));
        if rng.below(4) != 0 {
            // Entry 15, the last, open to everything for S and U.
            cfg2 = (cfg2 & !(0xff << 56)) | 0x1f << 56;
            code.constant(t0, (1 << 54) - 1);
            code.csrw(n::PMPADDR0 + 15, t0);
        }
        code.constant(t0, cfg0);
        code.csrw(n::PMPCFG0, t0);
        code.constant(t0, cfg2);
        code.csrw(n::PMPCFG2, t0);
        // The architecture asks for `sfence.vma` after a PMP change; the
        // model's TLB keeps translations whose page-table reads PMP now
        // refuses.
        code.word(0x1200_0073);
    }
    if rng.below(5) == 0 {
        // Never the breakpoint or the fetch faults: the stub's way to M.
        let medeleg = value(rng) & !(1 << 1 | 1 << 3 | 1 << 12);
        code.constant(t0, medeleg);
        code.csrw(n::MEDELEG, t0);
    }
    if rng.below(5) == 0 {
        code.constant(t0, value(rng));
        code.csrw(n::MIDELEG, t0);
    }
    let write_mie = rng.below(3) == 0;
    let mie = if rng.below(2) == 0 { value(rng) } else { 0 };
    if write_mie || body.waits {
        code.constant(t0, if body.waits { mie | 1 << 7 } else { mie });
        code.csrw(n::MIE, t0);
    }
    if rng.below(5) == 0 {
        code.constant(t0, value(rng));
        code.csrw(n::MIP, t0);
    }
    // The timer: due a few steps into the body, or never.
    // The timer: due a few steps into a body that waits, sometimes into
    // another, or never.
    let timer = rng.below(8);
    let delay = 5 + rng.below(40) as i64;
    if body.waits || timer < 1 {
        code.constant(t0, super::MTIMECMP);
        code.csr(2, n::TIME, 0, t1);
        code.op(Mnemonic::Addi, t1, t1, 0, delay);
        code.op(Mnemonic::Sd, 0, t0, t1, 0);
    } else if timer < 6 {
        code.constant(t0, super::MTIMECMP);
        code.op(Mnemonic::Addi, t1, 0, 0, -1);
        code.op(Mnemonic::Sd, 0, t0, t1, 0);
    }
    if rng.below(7) == 0 {
        // The interrupt generator: raise or lower MEIP, SEIP, MSIP, SSIP.
        let mask = rng.pick(&[1u64 << 11, 1 << 9, 1 << 3, 1 << 1, 0xa0a]) & {
            let pick = rng.below(16);
            (pick & 1) << 1 | (pick & 2) << 2 | (pick & 4) << 7 | (pick & 8) << 8 | 0xa0a
        };
        let level = u64::from(rng.below(3) == 0) << 31;
        code.constant(t0, super::SIG + 4);
        code.constant(t1, level | mask);
        code.op(Mnemonic::Sw, 0, t0, t1, 0);
    }
    if rng.below(10) == 0 {
        let counter = rng.pick(&[0x306u16, 0x106, 0x320]);
        code.constant(t0, value(rng));
        code.csrw(counter, t0);
    }
    code.constant(t0, mstatus(rng, body.mode));
    code.csrw(n::MSTATUS, t0);
    code.address(t0, body.va);
    code.csrw(n::MEPC, t0);
    // `sret` from a body goes to the stub, and from there to M.
    code.address(t0, BASE + STUB);
    code.csrw(n::SEPC, t0);
    code.word(MRET);
}

/// A value for a CSR of `BODY_CSRS` that a body writes with `csrrw` or
/// `csrrs`, or `None` when any value is safe. `next` is the next setup.
fn safe_value(rng: &mut Rng, csr: u16, space: &Space, next: u64, body: u64) -> Option<u64> {
    Some(match csr {
        n::STVEC => (BASE + STUB) | rng.pick(&[0, 1, 2]),
        // Never the setups: a body runs them in S or U, where a store of
        // theirs could write over the next setup.
        n::MEPC | n::SEPC => {
            let _ = next;
            rng.pick(&[body, BASE + STUB, 4])
        }
        n::MSCRATCH => next,
        n::SATP => satp(rng, space),
        n::MEDELEG => value(rng) & !(1 << 1 | 1 << 3 | 1 << 12),
        // Never MPP of M or SPP of S from a body: with `mepc` or `sepc` at
        // the body's start, an `mret` or `sret` would run the body again in
        // the same mode, and again.
        n::MSTATUS | n::SSTATUS => value(rng) & !(3 << 11 | 1 << 8),
        n::PMPCFG0 | n::PMPCFG2 => value(rng) & 0x7f7f_7f7f_7f7f_7f7f,
        _ => return None,
    })
}

/// Emit a body at `code`, ending with `ecall`: whether it holds a `wfi`.
fn body(code: &mut Code, rng: &mut Rng, space: &Space, next: u64, length: u64) -> bool {
    let start = code.here();
    let mut waits = false;
    for i in 0..length {
        let t = 1 + rng.below(31) as u8;
        // The first instruction is one of the forms of the group, each as
        // often: most bodies end at their first trap.
        let pick = if i == 0 {
            rng.pick(&[0u64, 1, 2, 3, 4, 5, 8, 9, 10, 11, 13, 16, 18])
        } else {
            rng.below(24)
        };
        let funct3 = match pick {
            0..=5 => [1u32, 2, 3, 5, 6, 7][pick as usize],
            _ => rng.pick(&[1u32, 2, 3, 5, 6, 7]),
        };
        match if i == 0 && pick <= 5 { 0 } else { pick } {
            0..=7 => {
                let csr = rng.pick(BODY_CSRS);
                let rd = rng.below(32) as u8;
                // `mepc` and `sepc` take whole values only: a set or a clear
                // of bits could point them into a setup or into the middle
                // of an instruction.
                let whole_only = csr == n::MEPC || csr == n::SEPC;
                if csr == n::MTVEC || csr == n::MIE || (whole_only && funct3 != 1) {
                    // Read only: a write of `mtvec` would break the chain,
                    // and one of `mie` could leave a `wfi` with no timer.
                    code.csr(rng.pick(&[2, 3]), csr, 0, rd);
                    continue;
                }
                let writes_value = matches!(funct3, 1 | 2);
                match safe_value(rng, csr, space, next, start) {
                    Some(value) if writes_value => {
                        code.constant(t, value);
                        code.csr(funct3, csr, t, rd);
                        if csr == n::SATP || csr == n::PMPCFG0 || csr == n::PMPCFG2 {
                            code.word(0x1200_0073);
                        }
                    }
                    Some(_) => {
                        // An immediate, or a clear: safe for every one of
                        // these but `medeleg` and `satp`, whose low bits an
                        // immediate may set.
                        let mut imm = rng.below(32) as u8;
                        if csr == n::MEDELEG || csr == n::SATP {
                            imm &= !0b1010;
                            if funct3 == 6 || csr == n::SATP {
                                imm = 0;
                            }
                        }
                        // A clear of `stvec` by a register could move it
                        // off the stub, onto code that traps into S again.
                        let source = match funct3 {
                            3 if csr == n::STVEC => 0,
                            3 => t,
                            _ => imm,
                        };
                        code.csr(funct3, csr, source, rd);
                        if csr == n::PMPCFG0 || csr == n::PMPCFG2 {
                            code.word(0x1200_0073);
                        }
                    }
                    None => {
                        let source = rng.below(32) as u8;
                        code.csr(funct3, csr, source, rd);
                        if (n::PMPADDR0..n::PMPADDR0 + 16).contains(&csr) {
                            code.word(0x1200_0073);
                        }
                    }
                }
            }
            8 => code.word(ECALL),
            9 => code.word(EBREAK),
            10 => code.half(C_EBREAK),
            11 | 12 => code.word(MRET),
            13..=15 => code.word(SRET),
            16 | 17 => {
                code.word(WFI);
                waits = true;
            }
            18 | 19 => {
                let (rs1, rs2) = (rng.below(32) as u32, rng.below(32) as u32);
                code.word(0x1200_0073 | rs2 << 20 | rs1 << 15);
            }
            20 | 21 => access(code, rng),
            22 => {
                // An instruction of no extension of G2.
                code.word(rng.pick(&[0u32, 0xffff_ffff, 0x0000_707f, 0x7020_0073]));
            }
            _ => code.op(
                Mnemonic::Addi,
                t,
                rng.below(32) as u8,
                0,
                rng.below(4096) as i64 - 2048,
            ),
        }
    }
    code.word(ECALL);
    waits
}

/// A load, store or AMO at a data window, through the 2 MiB mapping, or
/// at an address outside the model's memory map, and across pages.
fn access(code: &mut Code, rng: &mut Rng) {
    use Mnemonic::*;
    let t = 1 + rng.below(31) as u8;
    let (m, bytes) = rng.pick(&[
        (Ld, 8),
        (Lw, 4),
        (Lhu, 2),
        (Lb, 1),
        (Sd, 8),
        (Sw, 4),
        (Sh, 2),
        (Sb, 1),
        (LrD, 8),
        (ScD, 8),
        (AmoaddD, 8),
        (AmoswapW, 4),
    ]);
    let atomic = matches!(m, LrD | ScD | AmoaddD | AmoswapW);
    let offset = match rng.below(4) {
        // Across the two data pages.
        0 => 0x1000 - rng.below(bytes) - if atomic { 0 } else { 1 },
        _ => rng.below(0x2000 - 16) & if atomic { !(bytes - 1) } else { !0 },
    };
    match rng.below(8) {
        0 => code.constant(t, MEGA + DATA + offset),
        1 => code.constant(t, rng.pick(WILD)),
        2 => code.constant(t, MEGA_MISALIGNED + offset),
        _ => code.address(t, BASE + DATA + offset),
    }
    let other = rng.below(32) as u8;
    let word = match m {
        Ld | Lw | Lhu | Lb => encode(m, other, t, 0, 0),
        Sd | Sw | Sh | Sb => encode(m, 0, t, other, 0),
        LrD => encode(m, other, t, 0, 0),
        _ => encode(m, other, t, rng.below(32) as u8, 0),
    }
    .expect("an access");
    code.word(word);
}

/// A stream of the privileged group with `items` items.
pub fn stream(seed: u64, items: usize) -> Stream {
    let mut rng = Rng::new(seed);
    let mut image = vec![0u8; IMAGE];
    let (space, copies) = space(&mut rng, &mut image);
    // The stub: 32 `ebreak`, for a vectored `stvec` with low bits set too.
    for i in 0..32 {
        let at = (STUB + 4 * i) as usize;
        image[at..at + 4].copy_from_slice(&EBREAK.to_le_bytes());
    }
    // Each item draws its setup and its body from its own generator. A
    // body's size and contents do not depend on the address of the next
    // setup that it names, so the bodies are laid out first, then the
    // setups, and then the bodies are made again with those addresses.
    let mut setup_rngs: Vec<Rng> = (0..items).map(|_| Rng::new(rng.next_u64())).collect();
    let body_rngs: Vec<Rng> = (0..items).map(|_| Rng::new(rng.next_u64())).collect();
    let lengths: Vec<u64> = (0..items).map(|_| 1 + rng.below(6)).collect();
    // The bodies, one after the other in the code pages; some start just
    // before a page boundary, and a 2-byte gap puts a 32-bit instruction
    // across one.
    let mut starts = Vec::with_capacity(items);
    let mut waiting = Vec::with_capacity(items);
    let mut code = Code::new(BASE + CODE);
    for (k, body_rng) in body_rngs.iter().enumerate() {
        let boundary = (code.here() / 0x1000 + 1) * 0x1000;
        let before = rng.pick(&[2u64, 4, 6, 10, 14]);
        if boundary - code.here() < 0x100 && boundary - code.here() > before {
            while code.here() < boundary - before {
                code.half(0);
            }
        }
        if rng.below(3) == 0 {
            code.half(0x0001);
        }
        starts.push(code.here());
        waiting.push(body(
            &mut code,
            &mut body_rng.clone(),
            &space,
            0,
            lengths[k],
        ));
    }
    assert!(
        code.here() <= BASE + CODE + CODE_PAGES * 0x1000,
        "the bodies need more room"
    );
    place(&mut image, &code);
    let mut bodies: Vec<Body> = starts
        .iter()
        .zip(&waiting)
        .map(|(&va, &waits)| Body { va, mode: 0, waits })
        .collect();
    // The mode of each body: mostly the one its page is for.
    for body in &mut bodies {
        let page = ((body.va - BASE - CODE) / 0x1000) as usize;
        let user = space.user_code[page.min(CODE_PAGES as usize - 1)];
        body.mode = match (rng.below(16), user) {
            (0, _) => 3,
            (1, true) => 1,
            (1, false) => 0,
            (_, true) => 0,
            (_, false) => 1,
        };
    }
    // The setups: measured, then made with the addresses they name.
    let mut setup_at = Vec::with_capacity(items + 1);
    let mut at = BASE + SETUPS;
    for (k, setup_rng) in setup_rngs.iter().enumerate() {
        setup_at.push(at);
        let mut probe = Code::new(at);
        setup(
            &mut probe,
            &mut setup_rng.clone(),
            &space,
            at,
            bodies[k],
            k + 1 == items,
        );
        at = probe.here();
    }
    let end = at;
    setup_at.push(end);
    assert!(end + 4 <= BASE + SETUPS_END, "the setups need more room");
    let mut setups = Code::new(BASE + SETUPS);
    for k in 0..items {
        assert_eq!(setups.here(), setup_at[k]);
        setup(
            &mut setups,
            &mut setup_rngs[k],
            &space,
            setup_at[k + 1],
            bodies[k],
            k + 1 == items,
        );
    }
    assert_eq!(setups.here(), end);
    setups.op(Mnemonic::Jal, 0, 0, 0, 0);
    place(&mut image, &setups);
    // The bodies again, with the next setup of each.
    for (k, body_rng) in body_rngs.into_iter().enumerate() {
        let mut code = Code::new(starts[k]);
        let mut body_rng = body_rng;
        body(
            &mut code,
            &mut body_rng,
            &space,
            setup_at[k + 1],
            lengths[k],
        );
        place(&mut image, &code);
    }
    for (va, pa) in copies {
        let from = (va - BASE) as usize;
        let to = (pa - BASE) as usize;
        let page: Vec<u8> = image[from..from + 0x1000].to_vec();
        image[to..to + 0x1000].copy_from_slice(&page);
    }
    // Data pages of boundary values.
    for at in (DATA as usize..(DATA as usize + 0x2000)).step_by(8) {
        image[at..at + 8].copy_from_slice(&value(&mut rng).to_le_bytes());
    }
    let mut forms = BTreeMap::new();
    for body in &bodies {
        let mut at = (body.va - BASE) as usize;
        for _ in 0..64 {
            let low = u16::from_le_bytes([image[at], image[at + 1]]);
            let high = u16::from_le_bytes([image[at + 2], image[at + 3]]);
            let insn = decode::decode(low, high);
            *forms.entry(form(&insn)).or_insert(0) += 1;
            if low as u32 | (high as u32) << 16 == ECALL {
                break;
            }
            at += usize::from(insn.len);
        }
    }
    let mut initial = State {
        pc: BASE + SETUPS,
        ..State::default()
    };
    for register in 1..32 {
        initial.gpr[register] = value(&mut rng);
    }
    for &csr in super::PRIVILEGED_CSRS {
        initial.csrs.insert(csr, 0);
    }
    initial.csrs.insert(n::MSTATUS, crate::state::MSTATUS_RESET);
    let initial = super::legalized(&initial);
    Stream {
        memory: Memory::new(BASE, image).expect("stream image"),
        initial,
        end,
        forms,
    }
}

/// Copy `code` into the image.
fn place(image: &mut [u8], code: &Code) {
    let at = (code.at - BASE) as usize;
    image[at..at + code.bytes.len()].copy_from_slice(&code.bytes);
}

/// One probe of the CSR table (`tests/csrs.rs`): every one of the 4096 CSR
/// numbers read at `privilege`, with every counter enabled for it or none,
/// or every CSR of the table and of the boots' probes written with four
/// patterns, read back and restored. Traps go to a handler in M that adds
/// the cause and the trap count to the result and steps over the
/// instruction. The result is `x5`, folded from every value read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Probe {
    pub privilege: u8,
    pub counters: bool,
    pub writes: bool,
}

/// The probes that the regression file holds.
pub const PROBES: &[Probe] = &[
    Probe {
        privilege: 3,
        counters: true,
        writes: false,
    },
    Probe {
        privilege: 1,
        counters: true,
        writes: false,
    },
    Probe {
        privilege: 1,
        counters: false,
        writes: false,
    },
    Probe {
        privilege: 0,
        counters: true,
        writes: false,
    },
    Probe {
        privilege: 0,
        counters: false,
        writes: false,
    },
    Probe {
        privilege: 3,
        counters: true,
        writes: true,
    },
    Probe {
        privilege: 1,
        counters: true,
        writes: true,
    },
    Probe {
        privilege: 0,
        counters: true,
        writes: true,
    },
];

/// The size of a probe's image.
pub const PROBE_IMAGE: usize = 128 * 1024;
const PROBE_HANDLER: u64 = 0x100;
const PROBE_CODE: u64 = 0x200;

/// The CSRs that a write probe writes: every row of the table and the
/// numbers of `BODY_CSRS` that no row has.
pub fn probe_writes() -> Vec<u16> {
    let mut csrs: Vec<u16> = (0..4096u16)
        .filter(|&csr| crate::csr::lookup(csr).is_some())
        .chain(BODY_CSRS.iter().copied())
        .collect();
    csrs.sort_unstable();
    csrs.dedup();
    csrs
}

/// The image, the initial state and the end of a probe.
pub fn probe(probe: Probe) -> (Memory, State, u64) {
    let mut image = vec![0u8; PROBE_IMAGE];
    // The handler: x6 counts the traps, x5 takes the cause, the PC steps
    // over the 4-byte instruction.
    let mut h = Code::new(BASE + PROBE_HANDLER);
    h.op(Mnemonic::Addi, 6, 6, 0, 1);
    h.csr(2, 0x342, 0, 7);
    h.op(Mnemonic::Xor, 5, 5, 7, 0);
    h.op(Mnemonic::Add, 5, 5, 6, 0);
    h.csr(2, 0x341, 0, 7);
    h.op(Mnemonic::Addi, 7, 7, 0, 4);
    h.csrw(0x341, 7);
    h.word(MRET);
    place(&mut image, &h);
    let mut c = Code::new(BASE + PROBE_CODE);
    let fold = |c: &mut Code, register: u8| {
        c.op(Mnemonic::Xor, 5, 5, register, 0);
        c.op(Mnemonic::Rori, 5, 5, 0, 7);
    };
    if probe.writes {
        for csr in probe_writes() {
            for pattern in [u64::MAX, 0, 0x5555_5555_5555_5555, 0xaaaa_aaaa_aaaa_aaaa] {
                // x11 = the pattern, from a constant that a jump passes.
                c.constant(11, pattern);
                c.csr(1, csr, 11, 10);
                c.csr(2, csr, 0, 12);
                c.csr(1, csr, 10, 0);
                fold(&mut c, 12);
            }
        }
    } else {
        for csr in 0..4096u16 {
            c.csr(2, csr, 0, 10);
            fold(&mut c, 10);
        }
    }
    let end = c.here();
    c.op(Mnemonic::Jal, 0, 0, 0, 0);
    place(&mut image, &c);
    let mut initial = State {
        pc: BASE + PROBE_CODE,
        privilege: probe.privilege,
        ..State::default()
    };
    for &csr in super::PRIVILEGED_CSRS {
        initial.csrs.insert(csr, 0);
    }
    // FS Initial, and MPP at the probe's privilege, which every trap sets
    // again; `mtvec` at the handler; PMP open to S and U.
    initial.csrs.insert(
        0x300,
        crate::state::MSTATUS_RESET | 1 << 13 | u64::from(probe.privilege) << 11,
    );
    initial.csrs.insert(0x305, BASE + PROBE_HANDLER);
    initial.csrs.insert(0x3a2, 0x1f << 56);
    initial.csrs.insert(0x3bf, (1 << 54) - 1);
    let enable = if probe.counters { 0xffff_ffff } else { 0 };
    initial.csrs.insert(0x306, enable);
    initial.csrs.insert(0x106, enable);
    let initial = super::legalized(&initial);
    (Memory::new(BASE, image).expect("probe image"), initial, end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_privileged_stream_reaches_its_end_and_holds_the_forms() {
        let mut forms: BTreeMap<String, u64> = BTreeMap::new();
        let mut steps = 0;
        for seed in 0..12 {
            let s = stream(seed, 24);
            let executed = crate::oracle::executed(&s, 1 << 18)
                .unwrap_or_else(|error| panic!("seed {seed}: {error}"));
            steps += executed.steps;
            for (form, count) in executed.forms {
                *forms.entry(form).or_insert(0) += count;
            }
        }
        for form in FORMS {
            assert!(forms.contains_key(*form), "no {form}: {forms:?}");
        }
        assert!(steps > 1000);
    }

    #[test]
    fn every_probe_reaches_its_end() {
        for p in PROBES {
            let (memory, initial, end) = probe(*p);
            let s = Stream {
                memory,
                initial,
                end,
                forms: BTreeMap::new(),
            };
            crate::oracle::executed(&s, 1 << 20).unwrap_or_else(|error| panic!("{p:?}: {error}"));
        }
    }

    #[test]
    fn a_privileged_stream_follows_from_its_seed() {
        let a = stream(5, 16);
        let b = stream(5, 16);
        assert_eq!(a.memory, b.memory);
        assert_eq!(a.initial, b.initial);
    }
}
