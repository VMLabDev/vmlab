//! The CSRs of the hart (DESIGN.md G4, G5, G7, card C4): one table of every
//! CSR that the core holds, with its name and its access rule, the storage
//! of the machine and supervisor CSRs, and their reads and writes as the
//! Sail model makes them under `oracle/rv64-3b.json`: the WARL masks, the
//! views (`sstatus`, `sie` and `sip` of the machine registers), the counter
//! enables, and what a write asks of the core (a TLB flush, a change of the
//! translation mode, a write of `minstret`).
//!
//! The 104 CSRs that the three boots of M2 touch (DESIGN.md, "CSRs the
//! templates touch") each have a row here or are absent on purpose: the
//! probes `sstateen0`, `stimecmp`, `scountovf`, `mstateen0`, `mcyclecfg`,
//! `tselect`, `mtopi` and `pmpaddr16` have no row, so an access traps as
//! Illegal Instruction, as it does on the model with Smstateen, Sstc,
//! Sscofpmf, Smcntrpmf, Sdtrig and AIA off and 16 PMP entries.
//! `tests/csrs.rs` checks every one of the 4096 numbers against the
//! answers that the Sail C model gave (`oracle/csrs.txt`).
//!
//! Sources read: L1 (sail-riscv at `fc074f99`: `sys_regs.sail`,
//! `interrupt_regs.sail`, `counters.sail`, `zicntr_control.sail`,
//! `zihpm`, `sys_exceptions.sail`, `pmp_regs.sail`, `vmem.sail` for `satp`,
//! `sys_control.sail` for `check_CSR`, `zicsr_insts.sail` for `doCSR`), L2
//! (volume II, "Control and Status Registers", "Machine-Level ISA",
//! "Supervisor-Level ISA", "Physical Memory Protection").

use crate::state::{MSTATUS_FS, Privilege, State};

/// The CSR numbers that the core names.
pub mod number {
    pub const FFLAGS: u16 = 0x001;
    pub const FRM: u16 = 0x002;
    pub const FCSR: u16 = 0x003;
    pub const SSTATUS: u16 = 0x100;
    pub const SIE: u16 = 0x104;
    pub const STVEC: u16 = 0x105;
    pub const SCOUNTEREN: u16 = 0x106;
    pub const SENVCFG: u16 = 0x10a;
    pub const SSCRATCH: u16 = 0x140;
    pub const SEPC: u16 = 0x141;
    pub const SCAUSE: u16 = 0x142;
    pub const STVAL: u16 = 0x143;
    pub const SIP: u16 = 0x144;
    pub const SATP: u16 = 0x180;
    pub const MSTATUS: u16 = 0x300;
    pub const MISA: u16 = 0x301;
    pub const MEDELEG: u16 = 0x302;
    pub const MIDELEG: u16 = 0x303;
    pub const MIE: u16 = 0x304;
    pub const MTVEC: u16 = 0x305;
    pub const MCOUNTEREN: u16 = 0x306;
    pub const MENVCFG: u16 = 0x30a;
    pub const MCOUNTINHIBIT: u16 = 0x320;
    pub const MHPMEVENT3: u16 = 0x323;
    pub const MSCRATCH: u16 = 0x340;
    pub const MEPC: u16 = 0x341;
    pub const MCAUSE: u16 = 0x342;
    pub const MTVAL: u16 = 0x343;
    pub const MIP: u16 = 0x344;
    pub const PMPCFG0: u16 = 0x3a0;
    pub const PMPCFG2: u16 = 0x3a2;
    pub const PMPADDR0: u16 = 0x3b0;
    pub const MCYCLE: u16 = 0xb00;
    pub const MINSTRET: u16 = 0xb02;
    pub const MHPMCOUNTER3: u16 = 0xb03;
    pub const CYCLE: u16 = 0xc00;
    pub const TIME: u16 = 0xc01;
    pub const INSTRET: u16 = 0xc02;
    pub const HPMCOUNTER3: u16 = 0xc03;
    pub const MVENDORID: u16 = 0xf11;
    pub const MARCHID: u16 = 0xf12;
    pub const MIMPID: u16 = 0xf13;
    pub const MHARTID: u16 = 0xf14;
    pub const MCONFIGPTR: u16 = 0xf15;
}

use number::*;

/// The bits of `mip` and `mie`.
pub const SSI: u64 = 1 << 1;
pub const MSI: u64 = 1 << 3;
pub const STI: u64 = 1 << 5;
pub const MTI: u64 = 1 << 7;
pub const SEI: u64 = 1 << 9;
pub const MEI: u64 = 1 << 11;
/// The interrupts that the hart has: M and S software, timer, external.
pub const INTERRUPTS: u64 = SSI | MSI | STI | MTI | SEI | MEI;
/// What `mideleg` can delegate (`rv64-3b.json`).
pub const MIDELEG_WRITABLE: u64 = 0x222;
/// What `medeleg` can delegate (`rv64-3b.json`): every exception of G2
/// except the M-mode environment call.
pub const MEDELEG_WRITABLE: u64 = 0xb3ff;

/// `misa`: RV64 with A, B, C, D, F, I, M, S and U. It is read-only
/// (`mutable_misa` false in `rv64-3b.json`).
pub const MISA_VALUE: u64 = 0x8000_0000_0014_112f;

/// The fields of `mstatus`.
pub mod mstatus {
    pub const SIE: u64 = 1 << 1;
    pub const MIE: u64 = 1 << 3;
    pub const SPIE: u64 = 1 << 5;
    pub const MPIE: u64 = 1 << 7;
    pub const SPP: u64 = 1 << 8;
    pub const MPP: u64 = 3 << 11;
    pub const MPP_SHIFT: u32 = 11;
    pub const FS: u64 = 3 << 13;
    pub const MPRV: u64 = 1 << 17;
    pub const SUM: u64 = 1 << 18;
    pub const MXR: u64 = 1 << 19;
    pub const TVM: u64 = 1 << 20;
    pub const TW: u64 = 1 << 21;
    pub const TSR: u64 = 1 << 22;
    pub const SD: u64 = 1 << 63;
    /// What a write of `mstatus` can change.
    pub const WRITABLE: u64 =
        SIE | MIE | SPIE | MPIE | SPP | MPP | FS | MPRV | SUM | MXR | TVM | TW | TSR;
    /// The fields that `sstatus` shows: SD, UXL, MXR, SUM, FS, SPP, SPIE,
    /// SIE (and XS and VS, which are zero here).
    pub const SSTATUS: u64 = SD | 3 << 32 | MXR | SUM | FS | SPP | SPIE | SIE;
    /// What a write of `sstatus` can change.
    pub const SSTATUS_WRITABLE: u64 = MXR | SUM | FS | SPP | SPIE | SIE;
}

/// The bits of a PMP configuration byte.
pub mod pmpcfg {
    pub const R: u8 = 1 << 0;
    pub const W: u8 = 1 << 1;
    pub const X: u8 = 1 << 2;
    pub const A: u8 = 3 << 3;
    pub const L: u8 = 1 << 7;
}

/// The count of PMP entries (`rv64-3b.json`, M1).
pub const PMP_ENTRIES: usize = 16;

/// The machine and supervisor CSRs that the core stores. `mstatus`,
/// `fcsr`, `mcycle` and `minstret` are fields of `State` itself, because
/// the blocks read and write them. Every field resets to zero, as on the
/// model.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Csrs {
    pub medeleg: u64,
    pub mideleg: u64,
    pub mie: u64,
    /// The stored `mip`: SSIP, STIP and SEIP as software wrote them, MSIP
    /// and MTIP as the lines were at the start of the last step. MEIP, and
    /// what the platform drives of SEIP and SSIP, are not stored: they are
    /// added at the dispatch and at a read by an instruction.
    pub mip: u64,
    pub mtvec: u64,
    pub mcounteren: u64,
    pub menvcfg: u64,
    pub mcountinhibit: u64,
    pub mscratch: u64,
    pub mepc: u64,
    pub mcause: u64,
    pub mtval: u64,
    pub stvec: u64,
    pub scounteren: u64,
    pub senvcfg: u64,
    pub sscratch: u64,
    pub sepc: u64,
    pub scause: u64,
    pub stval: u64,
    pub satp: u64,
    pub pmpcfg: [u8; PMP_ENTRIES],
    pub pmpaddr: [u64; PMP_ENTRIES],
    /// `mhpmevent3` to `mhpmevent31` at their index; 0 to 2 are unused.
    pub mhpmevent: [u64; 32],
    /// `mhpmcounter3` to `mhpmcounter31` at their index. They hold what is
    /// written and do not count (DESIGN.md G2): no event selector of the
    /// platform reaches them.
    pub mhpmcounter: [u64; 32],
    /// What `mhartid` reads: the index of the hart in its machine (card
    /// C6). Read-only to the guest; zero on the model's single hart.
    pub mhartid: u64,
}

/// How the access of a CSR is decided, beyond the privilege bits and the
/// read-only bits of its number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// Every mode that the number allows.
    Always,
    /// A counter of `mcounteren` and `scounteren`, by its bit.
    Counter,
    /// `fflags`, `frm`, `fcsr`: only while FS is not Off. The lifters of
    /// card C3 run these accesses in the block.
    Fp,
    /// `satp`: not in S-mode under TVM.
    Satp,
}

/// One row of the table: `count` CSRs from `first`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    pub first: u16,
    pub count: u16,
    pub name: &'static str,
    pub access: Access,
}

const fn row(first: u16, name: &'static str) -> Row {
    Row {
        first,
        count: 1,
        name,
        access: Access::Always,
    }
}

const fn rows(first: u16, count: u16, name: &'static str, access: Access) -> Row {
    Row {
        first,
        count,
        name,
        access,
    }
}

/// Every CSR of the hart. A number outside it is an Illegal Instruction.
pub const TABLE: &[Row] = &[
    rows(FFLAGS, 1, "fflags", Access::Fp),
    rows(FRM, 1, "frm", Access::Fp),
    rows(FCSR, 1, "fcsr", Access::Fp),
    row(SSTATUS, "sstatus"),
    row(SIE, "sie"),
    row(STVEC, "stvec"),
    row(SCOUNTEREN, "scounteren"),
    row(SENVCFG, "senvcfg"),
    row(SSCRATCH, "sscratch"),
    row(SEPC, "sepc"),
    row(SCAUSE, "scause"),
    row(STVAL, "stval"),
    row(SIP, "sip"),
    rows(SATP, 1, "satp", Access::Satp),
    row(MSTATUS, "mstatus"),
    row(MISA, "misa"),
    row(MEDELEG, "medeleg"),
    row(MIDELEG, "mideleg"),
    row(MIE, "mie"),
    row(MTVEC, "mtvec"),
    row(MCOUNTEREN, "mcounteren"),
    row(MENVCFG, "menvcfg"),
    row(MCOUNTINHIBIT, "mcountinhibit"),
    rows(MHPMEVENT3, 29, "mhpmevent", Access::Always),
    row(MSCRATCH, "mscratch"),
    row(MEPC, "mepc"),
    row(MCAUSE, "mcause"),
    row(MTVAL, "mtval"),
    row(MIP, "mip"),
    row(PMPCFG0, "pmpcfg0"),
    row(PMPCFG2, "pmpcfg2"),
    rows(PMPADDR0, 16, "pmpaddr", Access::Always),
    row(MCYCLE, "mcycle"),
    row(MINSTRET, "minstret"),
    rows(MHPMCOUNTER3, 29, "mhpmcounter", Access::Always),
    rows(CYCLE, 1, "cycle", Access::Counter),
    rows(TIME, 1, "time", Access::Counter),
    rows(INSTRET, 1, "instret", Access::Counter),
    rows(HPMCOUNTER3, 29, "hpmcounter", Access::Counter),
    row(MVENDORID, "mvendorid"),
    row(MARCHID, "marchid"),
    row(MIMPID, "mimpid"),
    row(MHARTID, "mhartid"),
    row(MCONFIGPTR, "mconfigptr"),
];

/// The row of `csr`.
pub fn lookup(csr: u16) -> Option<&'static Row> {
    TABLE
        .iter()
        .find(|row| (row.first..row.first + row.count).contains(&csr))
}

/// The name of `csr`, with the index of a numbered family.
pub fn name(csr: u16) -> Option<String> {
    let row = lookup(csr)?;
    Some(if row.count == 1 {
        row.name.to_string()
    } else {
        let base = match row.first {
            MHPMEVENT3 | MHPMCOUNTER3 | HPMCOUNTER3 => 3,
            _ => 0,
        };
        format!("{}{}", row.name, csr - row.first + base)
    })
}

/// Whether the privilege `privilege` may make the access of `csr` (the
/// model's `check_CSR`): the privilege bits of the number, the read-only
/// bits against a write, and the row's rule.
pub fn accessible(state: &State, csr: u16, privilege: Privilege, write: bool) -> bool {
    let Some(row) = lookup(csr) else {
        return false;
    };
    if (privilege as u16) < (csr >> 8 & 3) {
        return false;
    }
    if write && csr >> 10 == 3 {
        return false;
    }
    match row.access {
        Access::Always => true,
        Access::Fp => state.mstatus & MSTATUS_FS != 0,
        Access::Counter => counter_enabled(state, u32::from(csr & 31), privilege),
        Access::Satp => privilege != Privilege::Supervisor || state.mstatus & mstatus::TVM == 0,
    }
}

/// Whether counter `index` (`cycle` 0, `time` 1, `instret` 2, the HPM
/// counters 3 to 31) may be read at `privilege`.
pub fn counter_enabled(state: &State, index: u32, privilege: Privilege) -> bool {
    let m = state.csr.mcounteren >> index & 1 == 1;
    let s = state.csr.scounteren >> index & 1 == 1;
    match privilege {
        Privilege::Machine => true,
        Privilege::Supervisor => m,
        Privilege::User => m && s,
    }
}

/// `mstatus` with SD set from FS (and XS and VS, which are zero).
pub fn with_sd(value: u64) -> u64 {
    if value & mstatus::FS == mstatus::FS {
        value | mstatus::SD
    } else {
        value & !mstatus::SD
    }
}

/// The model's `legalize_mstatus`: the writable fields from `value`, MPP 2
/// (no H) as U, SD from FS. SXL and UXL stay.
pub fn legalize_mstatus(old: u64, value: u64) -> u64 {
    let mut new = (old & !mstatus::WRITABLE) | (value & mstatus::WRITABLE);
    if new & mstatus::MPP == 2 << mstatus::MPP_SHIFT {
        new &= !mstatus::MPP;
    }
    with_sd(new)
}

/// The view of `mip` and the platform's interrupts that an instruction
/// reads, and that the dispatch takes: the stored bits with MEIP, SEIP and
/// SSIP of the platform added.
pub fn mip_with_platform(state: &State, lines: u64) -> u64 {
    state.csr.mip | (lines & (MEI | SEI | SSI))
}

/// The value of `csr` as the model's `read_CSR` gives it: the stored view
/// (for `mip` and `sip`, without the platform's lines). `time` is the
/// value of the clock now. The access is checked by the caller.
pub fn read(state: &State, csr: u16, time: u64) -> u64 {
    let c = &state.csr;
    match csr {
        FFLAGS => state.fcsr & 0x1f,
        FRM => state.fcsr >> 5 & 7,
        FCSR => state.fcsr & 0xff,
        SSTATUS => state.mstatus & mstatus::SSTATUS,
        SIE => c.mie & c.mideleg,
        STVEC => c.stvec,
        SCOUNTEREN => c.scounteren,
        SENVCFG => c.senvcfg,
        SSCRATCH => c.sscratch,
        SEPC => c.sepc & !1,
        SCAUSE => c.scause,
        STVAL => c.stval,
        SIP => c.mip & c.mideleg,
        SATP => c.satp,
        MSTATUS => state.mstatus,
        MISA => MISA_VALUE,
        MEDELEG => c.medeleg,
        MIDELEG => c.mideleg,
        MIE => c.mie,
        MTVEC => c.mtvec,
        MCOUNTEREN => c.mcounteren,
        MENVCFG => c.menvcfg,
        MCOUNTINHIBIT => c.mcountinhibit,
        0x323..=0x33f => c.mhpmevent[usize::from(csr - 0x320)],
        MSCRATCH => c.mscratch,
        MEPC => c.mepc & !1,
        MCAUSE => c.mcause,
        MTVAL => c.mtval,
        MIP => c.mip,
        PMPCFG0 | PMPCFG2 => {
            let first = usize::from(csr - PMPCFG0) * 4;
            c.pmpcfg[first..first + 8]
                .iter()
                .rev()
                .fold(0, |value, byte| value << 8 | u64::from(*byte))
        }
        0x3b0..=0x3bf => c.pmpaddr[usize::from(csr - PMPADDR0)],
        MCYCLE | CYCLE => state.cycle,
        MINSTRET | INSTRET => state.instret,
        0xb03..=0xb1f => c.mhpmcounter[usize::from(csr - MCYCLE)],
        0xc03..=0xc1f => c.mhpmcounter[usize::from(csr - CYCLE)],
        TIME => time,
        MHARTID => c.mhartid,
        MVENDORID | MARCHID | MIMPID | MCONFIGPTR => 0,
        _ => unreachable!("no CSR {csr:#x}"),
    }
}

/// What a write of a CSR asks of the core beyond the new value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Written {
    /// The PMP entries changed: every TLB entry holds stale rights.
    pub pmp: bool,
    /// `minstret` was written: the instruction does not count itself.
    pub minstret: bool,
}

/// The model's `legalize_cause`: a code that the hart cannot raise leaves
/// the register as it was. `scause` takes every code up to 31 as it is.
fn legalize_cause(old: u64, value: u64, scause: bool) -> u64 {
    let code = value & !(1 << 63);
    if scause && code <= 31 {
        return value;
    }
    let valid = if value >> 63 == 1 {
        matches!(code, 1 | 3 | 5 | 7 | 9 | 11)
    } else {
        matches!(code, 0..=9 | 11..=13 | 15)
    };
    if valid { value } else { old }
}

/// The model's `legalize_tvec` for `rv64-3b.json`: a mode of 2 or 3 keeps
/// the mode that was there, and the base is taken as it is.
fn legalize_tvec(old: u64, value: u64) -> u64 {
    if value & 3 >= 2 {
        (value & !3) | (old & 3)
    } else {
        value
    }
}

/// The model's `pmpWriteCfg`: a locked entry stays, R=0 with W=1 clears R,
/// W and X, the reserved bits 5 and 6 read zero. Every match type is
/// supported with a grain of 4 bytes.
fn pmp_write_cfg(old: u8, value: u8) -> u8 {
    if old & pmpcfg::L != 0 {
        return old;
    }
    let new = value & 0x9f;
    if new & pmpcfg::W != 0 && new & pmpcfg::R == 0 {
        new & !(pmpcfg::R | pmpcfg::W | pmpcfg::X)
    } else {
        new
    }
}

/// The match type TOR in a configuration byte.
const TOR: u8 = 1 << 3;

/// Write `value` to `csr` as the model's `write_CSR` does, with its WARL
/// rules. The access is checked by the caller.
pub fn write(state: &mut State, csr: u16, value: u64) -> Written {
    let mut written = Written::default();
    let c = &mut state.csr;
    match csr {
        FFLAGS => state.fcsr = (state.fcsr & 0xe0) | (value & 0x1f),
        FRM => state.fcsr = (state.fcsr & 0x1f) | (value & 7) << 5,
        FCSR => state.fcsr = value & 0xff,
        SSTATUS => {
            let lifted =
                (state.mstatus & !mstatus::SSTATUS_WRITABLE) | (value & mstatus::SSTATUS_WRITABLE);
            state.mstatus = legalize_mstatus(state.mstatus, lifted);
        }
        SIE => {
            let d = c.mideleg;
            c.mie = ((c.mie & !d) | (value & d)) & INTERRUPTS;
        }
        STVEC => c.stvec = legalize_tvec(c.stvec, value),
        SCOUNTEREN => c.scounteren = value & 0xffff_ffff,
        SENVCFG => c.senvcfg = value & 1,
        SSCRATCH => c.sscratch = value,
        SEPC => c.sepc = value & !1,
        SCAUSE => c.scause = legalize_cause(c.scause, value, true),
        STVAL => c.stval = value,
        SIP => {
            if c.mideleg & SSI != 0 {
                c.mip = (c.mip & !SSI) | (value & SSI);
            }
        }
        SATP => {
            // Bare, Sv39 and Sv48; another mode leaves `satp` as it was.
            let mode = value >> 60;
            // The ASID keeps its 16 bits (`asidlen`) and the PPN its 44
            // (56 bits of physical address less 12): the whole value.
            if matches!(mode, 0 | 8 | 9) {
                c.satp = value;
            }
        }
        MSTATUS => state.mstatus = legalize_mstatus(state.mstatus, value),
        MISA => {}
        MEDELEG => c.medeleg = value & MEDELEG_WRITABLE,
        MIDELEG => c.mideleg = value & MIDELEG_WRITABLE,
        MIE => c.mie = value & INTERRUPTS,
        MTVEC => c.mtvec = legalize_tvec(c.mtvec, value),
        MCOUNTEREN => c.mcounteren = value & 0xffff_ffff,
        MENVCFG => c.menvcfg = value & 1,
        MCOUNTINHIBIT => c.mcountinhibit = value & 0xffff_fffd,
        0x323..=0x33f => c.mhpmevent[usize::from(csr - 0x320)] = value & ((1 << 56) - 1),
        MSCRATCH => c.mscratch = value,
        MEPC => c.mepc = value & !1,
        MCAUSE => c.mcause = legalize_cause(c.mcause, value, false),
        MTVAL => c.mtval = value,
        MIP => c.mip = (c.mip & !(SSI | STI | SEI)) | (value & (SSI | STI | SEI)),
        PMPCFG0 | PMPCFG2 => {
            let first = usize::from(csr - PMPCFG0) * 4;
            for i in 0..8 {
                let entry = first + i;
                c.pmpcfg[entry] = pmp_write_cfg(c.pmpcfg[entry], (value >> (8 * i)) as u8);
            }
            written.pmp = true;
        }
        0x3b0..=0x3bf => {
            let n = usize::from(csr - PMPADDR0);
            let locked = c.pmpcfg[n] & pmpcfg::L != 0;
            let tor_locked = n + 1 < PMP_ENTRIES
                && c.pmpcfg[n + 1] & pmpcfg::L != 0
                && c.pmpcfg[n + 1] & pmpcfg::A == TOR;
            if !locked && !tor_locked {
                // 54 bits: the physical address of 56 bits over 4.
                c.pmpaddr[n] = value & ((1 << 54) - 1);
            }
            written.pmp = true;
        }
        MCYCLE => state.cycle = value,
        MINSTRET => {
            state.instret = value;
            written.minstret = true;
        }
        0xb03..=0xb1f => c.mhpmcounter[usize::from(csr - MCYCLE)] = value,
        _ => unreachable!("no writable CSR {csr:#x}"),
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_names_each_number_once() {
        let mut seen = std::collections::BTreeSet::new();
        for row in TABLE {
            for csr in row.first..row.first + row.count {
                assert!(seen.insert(csr), "{csr:#x} twice");
            }
        }
        assert_eq!(name(0xb1f).as_deref(), Some("mhpmcounter31"));
        assert_eq!(name(0x3bf).as_deref(), Some("pmpaddr15"));
        assert_eq!(name(0x3c0), None);
    }

    #[test]
    fn causes_that_the_hart_cannot_raise_are_ignored() {
        assert_eq!(legalize_cause(5, 14, false), 5);
        assert_eq!(legalize_cause(5, 10, false), 5);
        assert_eq!(legalize_cause(5, 1 << 63 | 9, false), 1 << 63 | 9);
        assert_eq!(legalize_cause(5, 1 << 63 | 13, false), 5);
        assert_eq!(legalize_cause(5, 14, true), 14);
        assert_eq!(legalize_cause(5, 40, true), 5);
    }

    #[test]
    fn mpp_two_is_user() {
        let value = legalize_mstatus(0xa_0000_0000, 2 << 11 | 1 << 3);
        assert_eq!(value, 0xa_0000_0000 | 1 << 3);
    }

    #[test]
    fn a_write_only_pmp_entry_loses_its_rights() {
        assert_eq!(pmp_write_cfg(0, 0x1a), 0x18);
        assert_eq!(pmp_write_cfg(0x80, 0x1f), 0x80);
        assert_eq!(pmp_write_cfg(0, 0xff), 0x9f);
    }
}
