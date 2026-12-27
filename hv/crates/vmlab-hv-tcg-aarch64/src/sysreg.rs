//! The system registers as one table (DESIGN.md G3e): each row gives a
//! register its storage, its reset value, who may read and write it, and the
//! bits that a write changes. The key is the encoding of the LLVM tables
//! (op0:op1:CRn:CRm:op2), so an access without a row is known by name.
//!
//! Sources read (DESIGN.md "Sources"):
//! - S1: `generated/sysreg.rs`, for the names and the encodings.
//! - S6: the answers of a running QEMU `cortex-a53`. The probe
//!   `examples/a64_sysprobe.rs` read and wrote every one of the 32,768
//!   encodings at EL1 and at EL0, and its output is the committed file
//!   `tests/qemu-cortex-a53-sysregs.txt`. The reset values, the write masks
//!   and the syndromes of this file are those answers. The tests below
//!   compare the table with that file, and `QEMU_DIFFERENCES` is the
//!   allow-list of the rows that differ by decision (G2, V5).
//! - No file of S2 to S5 was opened, and no text of the Arm manual. What a
//!   register is for is general knowledge of the architecture's public
//!   register names. QEMU's source was not read (X1).

use crate::generated::decode::Features;
use crate::state::State;
use crate::timer::{self, Timer};

/// The 16-bit encoding of a register: op0:op1:CRn:CRm:op2.
pub const fn encoding(op0: u16, op1: u16, crn: u16, crm: u16, op2: u16) -> u16 {
    (op0 << 14) | (op1 << 11) | (crn << 7) | (crm << 3) | op2
}

/// Which direction of access an exception level has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rw {
    None,
    Ro,
    Wo,
    Rw,
}

impl Rw {
    fn allows(self, write: bool) -> bool {
        match self {
            Self::None => false,
            Self::Ro => !write,
            Self::Wo => write,
            Self::Rw => true,
        }
    }
}

/// A control bit that opens an EL0 access. While it is closed the access
/// traps to EL1 as a trapped system instruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gate {
    /// No control bit: the access is open.
    Open,
    /// SCTLR_EL1.UMA: DAIF.
    Uma,
    /// SCTLR_EL1.UCT: CTR_EL0.
    Uct,
    /// CNTKCTL_EL1.EL0PCTEN: the physical counter.
    PhysicalCounter,
    /// CNTKCTL_EL1.EL0VCTEN: the virtual counter.
    VirtualCounter,
    /// Either of the two: CNTFRQ_EL0.
    AnyCounter,
    /// CNTKCTL_EL1.EL0PTEN: the physical timer.
    PhysicalTimer,
    /// CNTKCTL_EL1.EL0VTEN: the virtual timer.
    VirtualTimer,
    /// MDSCR_EL1.TDCC clear: the debug communication channel.
    Dcc,
}

/// A register whose value is not a stored word of the table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Special {
    Nzcv,
    Daif,
    CurrentEl,
    SpSel,
    Fpcr,
    Fpsr,
    SpEl0,
    /// DCZID_EL0: the block size, and DZP for the level that reads.
    Dczid,
    /// CCSIDR_EL1: the cache that CSSELR_EL1 selects.
    Ccsidr,
    /// ISR_EL1: the interrupt lines.
    Isr,
    /// OSLAR_EL1: bit 0 goes to OSLSR_EL1.OSLK.
    Oslar,
    /// DBGCLAIMSET_EL1: reads as the eight claim tags that exist, and a
    /// write sets tags.
    ClaimSet,
    /// DBGCLAIMCLR_EL1: reads as the tags that are set, and a write clears
    /// tags. The tags are the word of this row.
    ClaimClear,
    /// CNTPCT_EL0 and CNTVCT_EL0.
    Counter,
    /// CNT[PV]_CTL_EL0 and CNTH[PV]_CTL_EL2, by the timer of `timer`:
    /// `timer::PHYSICAL`, `VIRTUAL`, `HYP_PHYSICAL` or `HYP_VIRTUAL`.
    TimerControl(u8),
    /// CNT[PV]_CVAL_EL0 and CNTH[PV]_CVAL_EL2.
    TimerCompare(u8),
    /// CNT[PV]_TVAL_EL0 and CNTH[PV]_TVAL_EL2.
    TimerValue(u8),
    /// SP_EL1, which EL2 reaches by name (E3 of phase asahi).
    SpEl1,
    /// A name of another register (`ALIASES`). An access reaches that
    /// register: `redirect` turns the row into its row first.
    Alias,
    /// PSTATE.PAN in the bit 22 (N1).
    Pan,
    /// PSTATE.UAO in the bit 23 (N6).
    Uao,
    /// PSTATE.DIT in bit 24.
    Dit,
    /// PSTATE.SSBS in bit 12.
    Ssbs,
    /// ICH_ELRSR_EL2: a bit for each list register whose State field (the
    /// bits 63 and 62) is zero (E9 of phase asahi).
    IchElrsr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A word of `System::regs`. A write changes the bits of `mask`.
    Stored,
    Special(Special),
    /// The register has a name and this CPU does not have it: an access is
    /// undefined. The text says why.
    Absent(&'static str),
}

#[derive(Clone, Copy, Debug)]
pub struct Row {
    pub name: &'static str,
    pub encoding: u16,
    pub kind: Kind,
    pub el1: Rw,
    pub el0: Rw,
    /// The access of EL2, on a model with EL2 (`Extensions::EL2`). Every
    /// register of EL1 is one of EL2 too, with the access of EL1, and a
    /// register of EL2 has no access below it.
    pub el2: Rw,
    pub gate: Gate,
    pub reset: u64,
    /// The bits that a write changes.
    pub mask: u64,
    /// What a write stores for the value that the guest gives, before the
    /// mask.
    pub hook: Option<fn(u64) -> u64>,
    /// The extensions of the CPU model that the register belongs to: on a
    /// model without one of them an access is undefined, as for a register
    /// without a row (section N of phase-aarch64-v8x).
    pub needs: Extensions,
    /// The ID field that a model must have for the register to exist
    /// (phase-aarch64-v8x B2: a model names a feature in its ID registers,
    /// and has all of it). Without it an access is undefined. `None`: every
    /// model has the register.
    pub requires: Option<IdField>,
}

/// A field of four bits of an ID register, and the least value that it
/// must have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IdField {
    /// The encoding of the ID register.
    pub register: u16,
    pub shift: u8,
    pub least: u8,
    /// A second field of the same register that gives the feature as well:
    /// pointer authentication with the architected algorithm (APA, GPA) or
    /// with an IMPLEMENTATION DEFINED one (API, GPI), which `apple-m1`
    /// names (phase asahi C4, card Z22).
    pub or_shift: Option<u8>,
}

impl IdField {
    /// Whether the registers of `system` have the field at its least value.
    pub fn holds(self, system: &System) -> bool {
        let row = find(self.register).expect("an ID field names a register of the table");
        let at_least = |shift: u8| (system.regs[row] >> shift) & 15 >= u64::from(self.least);
        at_least(self.shift) || self.or_shift.is_some_and(at_least)
    }
}

/// ID_AA64MMFR1_EL1.LO: the LORegions registers (LOR, N2).
pub const LO: IdField = IdField {
    register: 0xc039,
    shift: 16,
    least: 1,
    or_shift: None,
};
/// ID_AA64PFR0_EL1.DIT: PSTATE.DIT (N9).
pub const DIT: IdField = IdField {
    register: 0xc020,
    shift: 48,
    least: 1,
    or_shift: None,
};
/// ID_AA64PFR1_EL1.SSBS: PSTATE.SSBS from 1, and `MSR` and `MRS` of it
/// from 2 (N13).
pub const SSBS: IdField = IdField {
    register: 0xc021,
    shift: 4,
    least: 1,
    or_shift: None,
};
pub const SSBS2: IdField = IdField {
    register: 0xc021,
    shift: 4,
    least: 2,
    or_shift: None,
};

/// ID_AA64ISAR1_EL1.APA: pointer authentication with the architected
/// algorithm, QARMA5 (I16, card Y13). 1 is FEAT_PAuth, 3 adds FEAT_PAuth2,
/// 4 FEAT_FPAC and 5 FEAT_FPACCOMBINE (`helpers::pauth::Level`). Or API
/// (the bits 11 to 8), the same with an IMPLEMENTATION DEFINED algorithm,
/// which `apple-m1` names (phase asahi C4, card Z22).
pub const APA: IdField = IdField {
    register: 0xc031,
    shift: 4,
    least: 1,
    or_shift: Some(8),
};
/// ID_AA64ISAR1_EL1.GPA: `PACGA` with the architected algorithm, or GPI
/// (the bits 31 to 28) with an IMPLEMENTATION DEFINED one (card Z22).
pub const GPA: IdField = IdField {
    register: 0xc031,
    shift: 24,
    least: 1,
    or_shift: Some(28),
};

const ALL: u64 = u64::MAX;
const PMU: &str = "this CPU has no PMU (DESIGN.md V5)";

const fn stored(name: &'static str, encoding: u16, reset: u64, mask: u64) -> Row {
    Row {
        name,
        encoding,
        kind: Kind::Stored,
        el1: Rw::Rw,
        el0: Rw::None,
        el2: Rw::Rw,
        gate: Gate::Open,
        reset,
        mask,
        hook: None,
        needs: Extensions::NONE,
        requires: None,
    }
}

/// A breakpoint control register stores the byte address select as two
/// pairs of equal bits: bit 5 also in bit 6, and bit 7 also in bit 8. The
/// lockstep of card C6 found it at a write of 0x...756a, which QEMU reads
/// back as 0x...746a (S6).
fn breakpoint_control(value: u64) -> u64 {
    let pairs = (value & (1 << 5 | 1 << 7)) << 1;
    (value & !(1 << 6 | 1 << 8)) | pairs
}

const fn bcr(name: &'static str, encoding: u16) -> Row {
    let mut row = stored(name, encoding, 0, ALL);
    row.hook = Some(breakpoint_control);
    row
}

/// A register that EL1 reads and nothing writes.
const fn id(name: &'static str, encoding: u16) -> Row {
    let mut row = stored(name, encoding, 0, 0);
    row.el1 = Rw::Ro;
    row.el2 = Rw::Ro;
    row
}

const fn special(name: &'static str, encoding: u16, what: Special, el1: Rw) -> Row {
    let mut row = stored(name, encoding, 0, ALL);
    row.kind = Kind::Special(what);
    row.el1 = el1;
    row.el2 = el1;
    row
}

/// A name that EL2 reaches another register by (`ALIASES`). It has no
/// storage of its own.
const fn alias(name: &'static str, encoding: u16) -> Row {
    special(name, encoding, Special::Alias, Rw::Rw).at_el2()
}

/// HCR_EL2.E2H (E1 of phase asahi): reads as one and ignores a write, as
/// Linux says of the Apple cores.
pub const HCR_E2H: u64 = 1 << 34;
/// HCR_EL2.TGE: EL0 runs in the regime of EL2, and every exception from it
/// goes to EL2.
pub const HCR_TGE: u64 = 1 << 27;
/// HCR_EL2.RW: EL1 is AArch64, which it always is on this CPU.
pub const HCR_RW: u64 = 1 << 31;
/// HCR_EL2.FMO, IMO and AMO: FIQ, IRQ and SError go to EL2.
pub const HCR_FMO: u64 = 1 << 3;
pub const HCR_IMO: u64 = 1 << 4;
pub const HCR_AMO: u64 = 1 << 5;
/// HCR_EL2.HCD: `HVC` is undefined.
pub const HCR_HCD: u64 = 1 << 29;
/// The bits of HCR_EL2 that E9 of phase asahi acts on: stage 2 and the
/// traps of a hypervisor, for a guest at EL1 and EL0 while TGE is clear.
/// VM: stage 2 of the regime EL1&0 is on.
pub const HCR_VM: u64 = 1;
/// PTW: a descriptor of stage 1 in Device memory of stage 2 faults.
pub const HCR_PTW: u64 = 1 << 2;
/// VF, VI: a virtual FIQ and a virtual IRQ are pending, for EL1 and EL0
/// while FMO and IMO are set.
pub const HCR_VF: u64 = 1 << 6;
pub const HCR_VI: u64 = 1 << 7;
/// FB: the TLB invalidations of EL1 reach every CPU.
pub const HCR_FB: u64 = 1 << 9;
/// TWI, TWE: `WFI` and `WFE` at EL1 and EL0 trap to EL2.
pub const HCR_TWI: u64 = 1 << 13;
pub const HCR_TWE: u64 = 1 << 14;
/// TID1, TID2, TID3: reads of the ID registers of group 1 (AIDR_EL1,
/// REVIDR_EL1), group 2 (the cache ID registers, CTR_EL0) and group 3
/// (the ID space) at EL1 and EL0 trap to EL2.
pub const HCR_TID1: u64 = 1 << 16;
pub const HCR_TID2: u64 = 1 << 17;
pub const HCR_TID3: u64 = 1 << 18;
/// TSC: `SMC` at EL1 traps to EL2.
pub const HCR_TSC: u64 = 1 << 19;
/// TIDCP: the registers of the implementation (op0 3, CRn 11 and 15) at
/// EL1 and EL0 trap to EL2.
pub const HCR_TIDCP: u64 = 1 << 20;
/// TACR: ACTLR_EL1 at EL1 traps to EL2.
pub const HCR_TACR: u64 = 1 << 21;
/// TSW: the cache maintenance by set and way at EL1 traps to EL2.
pub const HCR_TSW: u64 = 1 << 22;
/// TPCP: the cache maintenance to the point of coherency (and of
/// persistence) traps to EL2. TPU: that to the point of unification.
pub const HCR_TPCP: u64 = 1 << 23;
pub const HCR_TPU: u64 = 1 << 24;
/// TTLB: `TLBI` at EL1 traps to EL2.
pub const HCR_TTLB: u64 = 1 << 25;
/// TVM: writes of the controls of the memory of EL1 trap to EL2. TRVM:
/// their reads.
pub const HCR_TVM: u64 = 1 << 26;
pub const HCR_TRVM: u64 = 1 << 30;
/// TDZ: `DC ZVA` at EL1 and EL0 traps to EL2.
pub const HCR_TDZ: u64 = 1 << 28;
/// TLOR: the LORegions registers at EL1 trap to EL2.
pub const HCR_TLOR: u64 = 1 << 35;

/// The bits of HCR_EL2 that a write changes: the bits 37 to 0, those of
/// Armv8.0 to v8.5 that QEMU's `max` stores too (the probe
/// `tests/qemu-max-el2-sysregs.txt`), stored, and acted on as far as E1 to
/// E8 of phase asahi go (TGE, the routing bits, HCD). The traps of a
/// hypervisor are E9.
const HCR_EL2_MASK: u64 = 0x0000_003f_ffff_ffff;
/// MDCR_EL2: HPMN, TPMCR, TPM, HPME, TDE, TDA, TDOSA, TDRA, without a
/// PMU the counters field stays at zero.
const MDCR_EL2_MASK: u64 = 0x0fe0;
/// VTCR_EL2 of Armv8.0: T0SZ, SL0, IRGN0, ORGN0, SH0, TG0, PS, VS, and
/// bit 31, which reads as one.
const VTCR_EL2_MASK: u64 = 0x000f_ffff;
/// HPFAR_EL2.FIPA: the bits 47 to 12 of a faulting IPA, in 43 to 4.
const HPFAR_EL2_MASK: u64 = 0x0000_0fff_ffff_fff0;
/// CNTHCTL_EL2 with E2H set: EL0PCTEN, EL0VCTEN, EVNTEN, EVNTDIR, EVNTI,
/// EL0VTEN, EL0PTEN, EL1PCTEN and EL1PTEN.
const CNTHCTL_EL2_MASK: u64 = 0x0fff;

/// ICC_SRE_EL1 and ICC_SRE_EL2 on a model with a GICv3 virtual CPU
/// interface: SRE, DFB and DIF read as one, the system register interface
/// only (E9 of phase asahi).
const ICC_SRE_RAO: u64 = 7;
/// ICH_VTR_EL2 of that model: four list registers, five bits of priority
/// and of preemption, 16 bits of interrupt ID, SEIS, A3V and TDS. The
/// value is ours (mark D): no source gives the M1's.
const ICH_VTR: u64 = 4 << 29 | 4 << 26 | 1 << 22 | 1 << 21 | 1 << 19 | 3;
/// The list registers of that model (`ICH_VTR`).
pub const ICH_LIST_REGISTERS: usize = 4;

/// The value that a write of HCR_EL2 stores: E2H stays set.
fn hcr_write(value: u64) -> u64 {
    value | HCR_E2H
}

const fn hcr() -> Row {
    let mut row = stored("HCR_EL2", 0xe088, HCR_E2H, HCR_EL2_MASK).at_el2();
    row.hook = Some(hcr_write);
    row
}

const fn absent(name: &'static str, encoding: u16, why: &'static str) -> Row {
    let mut row = stored(name, encoding, 0, 0);
    row.kind = Kind::Absent(why);
    row.el1 = Rw::None;
    row.el2 = Rw::None;
    row
}

impl Row {
    const fn reset(mut self, value: u64) -> Self {
        self.reset = value;
        self
    }

    const fn el0(mut self, access: Rw, gate: Gate) -> Self {
        self.el0 = access;
        self.gate = gate;
        self
    }

    const fn needs(mut self, extensions: Extensions) -> Self {
        self.needs = self.needs.with(extensions);
        self
    }

    const fn requires(mut self, field: IdField) -> Self {
        self.requires = Some(field);
        self
    }

    /// A register of EL2: EL2 has the access that the row gave EL1, EL1
    /// and EL0 have none, and only a model with EL2 has it.
    const fn at_el2(mut self) -> Self {
        self.el2 = self.el1;
        self.el1 = Rw::None;
        self.el0 = Rw::None;
        self.gate = Gate::Open;
        self.needs = self.needs.with(Extensions::EL2);
        self
    }
}

/// The name of the row that answers for the unallocated encodings of the ID
/// space (op0 3, op1 0, CRn 0, CRm 1 to 7): they read as zero.
pub const ID_RESERVED: &str = "ID_RESERVED";

/// Every register of the CPU. The order is the order of the storage.
pub const ROWS: &[Row] = &[
    // --- debug: stored, and no breakpoint or watchpoint acts (V3) ---------
    stored("OSDTRRX_EL1", 0x8002, 0, 0),
    stored("DBGBVR0_EL1", 0x8004, 0, ALL),
    bcr("DBGBCR0_EL1", 0x8005),
    stored("DBGWVR0_EL1", 0x8006, 0, !3),
    stored("DBGWCR0_EL1", 0x8007, 0, ALL),
    stored("DBGBVR1_EL1", 0x800c, 0, ALL),
    bcr("DBGBCR1_EL1", 0x800d),
    stored("DBGWVR1_EL1", 0x800e, 0, !3),
    stored("DBGWCR1_EL1", 0x800f, 0, ALL),
    stored("MDCCINT_EL1", 0x8010, 0, 0),
    stored("MDSCR_EL1", 0x8012, 0, ALL),
    stored("DBGBVR2_EL1", 0x8014, 0, ALL),
    bcr("DBGBCR2_EL1", 0x8015),
    stored("DBGWVR2_EL1", 0x8016, 0, !3),
    stored("DBGWCR2_EL1", 0x8017, 0, ALL),
    stored("OSDTRTX_EL1", 0x801a, 0, 0),
    stored("DBGBVR3_EL1", 0x801c, 0, ALL),
    bcr("DBGBCR3_EL1", 0x801d),
    stored("DBGWVR3_EL1", 0x801e, 0, !3),
    stored("DBGWCR3_EL1", 0x801f, 0, ALL),
    stored("DBGBVR4_EL1", 0x8024, 0, ALL),
    bcr("DBGBCR4_EL1", 0x8025),
    stored("DBGBVR5_EL1", 0x802c, 0, ALL),
    bcr("DBGBCR5_EL1", 0x802d),
    stored("OSECCR_EL1", 0x8032, 0, 0),
    id("MDRAR_EL1", 0x8080),
    special("OSLAR_EL1", 0x8084, Special::Oslar, Rw::Wo),
    // OSLM says that the OS lock is implemented, and OSLK that it is set.
    id("OSLSR_EL1", 0x808c).reset(0xa),
    stored("OSDLR_EL1", 0x809c, 0, 1),
    special("DBGCLAIMSET_EL1", 0x83c6, Special::ClaimSet, Rw::Rw),
    special("DBGCLAIMCLR_EL1", 0x83ce, Special::ClaimClear, Rw::Rw),
    id("MDCCSR_EL0", 0x9808).el0(Rw::Ro, Gate::Dcc),
    stored("DBGDTR_EL0", 0x9820, 0, 0).el0(Rw::Rw, Gate::Dcc),
    // The same encoding is DBGDTRTX_EL0 for a write.
    stored("DBGDTRRX_EL0", 0x9828, 0, 0).el0(Rw::Rw, Gate::Dcc),
    // --- identification (G2): the values of the 3d CPU -----------------------
    // Implementer 0 is reserved for software. The part number is ours.
    id("MIDR_EL1", 0xc000).reset(0x000f_3d00),
    id("MPIDR_EL1", 0xc005).reset(0x8000_0000),
    id("REVIDR_EL1", 0xc006),
    // No AArch32 at any level: its ID registers read as zero.
    id("ID_PFR0_EL1", 0xc008),
    id("ID_PFR1_EL1", 0xc009),
    id("ID_DFR0_EL1", 0xc00a),
    id("ID_AFR0_EL1", 0xc00b),
    id("ID_MMFR0_EL1", 0xc00c),
    id("ID_MMFR1_EL1", 0xc00d),
    id("ID_MMFR2_EL1", 0xc00e),
    id("ID_MMFR3_EL1", 0xc00f),
    id("ID_ISAR0_EL1", 0xc010),
    id("ID_ISAR1_EL1", 0xc011),
    id("ID_ISAR2_EL1", 0xc012),
    id("ID_ISAR3_EL1", 0xc013),
    id("ID_ISAR4_EL1", 0xc014),
    id("ID_ISAR5_EL1", 0xc015),
    id("ID_MMFR4_EL1", 0xc016),
    id("ID_ISAR6_EL1", 0xc017),
    id("MVFR0_EL1", 0xc018),
    id("MVFR1_EL1", 0xc019),
    id("MVFR2_EL1", 0xc01a),
    id("ID_PFR2_EL1", 0xc01c),
    id("ID_DFR1_EL1", 0xc01d),
    id("ID_MMFR5_EL1", 0xc01e),
    // EL0 and EL1 in AArch64 only, FP and AdvSIMD, no EL2 and no EL3.
    id("ID_AA64PFR0_EL1", 0xc020).reset(0x11),
    id("ID_AA64PFR1_EL1", 0xc021),
    id("ID_AA64PFR2_EL1", 0xc022),
    id("ID_AA64ZFR0_EL1", 0xc024),
    id("ID_AA64SMFR0_EL1", 0xc025),
    id("ID_AA64FPFR0_EL1", 0xc027),
    // Debug of Armv8.0, six breakpoints, four watchpoints, no PMU (V5).
    id("ID_AA64DFR0_EL1", 0xc028).reset(0x1030_5006),
    id("ID_AA64DFR1_EL1", 0xc029),
    id("ID_AA64DFR2_EL1", 0xc02a),
    id("ID_AA64AFR0_EL1", 0xc02c),
    id("ID_AA64AFR1_EL1", 0xc02d),
    // AES with PMULL, SHA1, SHA2 and CRC32.
    id("ID_AA64ISAR0_EL1", 0xc030).reset(0x0001_1120),
    id("ID_AA64ISAR1_EL1", 0xc031),
    id("ID_AA64ISAR2_EL1", 0xc032),
    id("ID_AA64ISAR3_EL1", 0xc033),
    // 40 bits of physical address, 16 bits of ASID, the 4K granule only,
    // and little-endian only.
    id("ID_AA64MMFR0_EL1", 0xc038).reset(0x0f00_0022),
    id("ID_AA64MMFR1_EL1", 0xc039),
    id("ID_AA64MMFR2_EL1", 0xc03a),
    id("ID_AA64MMFR3_EL1", 0xc03b),
    id("ID_AA64MMFR4_EL1", 0xc03c),
    id(ID_RESERVED, 0xc01b),
    // --- control -----------------------------------------------------------
    stored("SCTLR_EL1", 0xc080, 0x00c5_0838, 0xf3ff_f01f_ffff_ffff),
    stored("ACTLR_EL1", 0xc081, 0, 0),
    stored("CPACR_EL1", 0xc082, 0, ALL),
    stored("TTBR0_EL1", 0xc100, 0, ALL),
    stored("TTBR1_EL1", 0xc101, 0, ALL),
    stored("TCR_EL1", 0xc102, 0, ALL),
    // The keys of pointer authentication (I16, card Y13), on a model with
    // its ID field: the four of the pointers and the generic key.
    stored("APIAKeyLo_EL1", 0xc108, 0, ALL).requires(APA),
    stored("APIAKeyHi_EL1", 0xc109, 0, ALL).requires(APA),
    stored("APIBKeyLo_EL1", 0xc10a, 0, ALL).requires(APA),
    stored("APIBKeyHi_EL1", 0xc10b, 0, ALL).requires(APA),
    stored("APDAKeyLo_EL1", 0xc110, 0, ALL).requires(APA),
    stored("APDAKeyHi_EL1", 0xc111, 0, ALL).requires(APA),
    stored("APDBKeyLo_EL1", 0xc112, 0, ALL).requires(APA),
    stored("APDBKeyHi_EL1", 0xc113, 0, ALL).requires(APA),
    stored("APGAKeyLo_EL1", 0xc118, 0, ALL).requires(GPA),
    stored("APGAKeyHi_EL1", 0xc119, 0, ALL).requires(GPA),
    stored("SPSR_EL1", 0xc200, 0, ALL),
    stored("ELR_EL1", 0xc201, 0, ALL),
    special("SP_EL0", 0xc208, Special::SpEl0, Rw::Rw),
    special("SPSel", 0xc210, Special::SpSel, Rw::Rw),
    special("CurrentEL", 0xc212, Special::CurrentEl, Rw::Ro),
    special("PAN", 0xc213, Special::Pan, Rw::Rw).needs(Extensions::PAN),
    special("UAO", 0xc214, Special::Uao, Rw::Rw).needs(Extensions::UAO),
    stored("AFSR0_EL1", 0xc288, 0, 0),
    stored("AFSR1_EL1", 0xc289, 0, 0),
    stored("ESR_EL1", 0xc290, 0, ALL),
    // RAS (N8): no error record.
    id("ERRIDR_EL1", 0xc298).needs(Extensions::RAS),
    stored("FAR_EL1", 0xc300, 0, ALL),
    stored("PAR_EL1", 0xc3a0, 0, ALL),
    stored("MAIR_EL1", 0xc510, 0, ALL),
    stored("AMAIR_EL1", 0xc518, 0, 0),
    stored("VBAR_EL1", 0xc600, 0, !0x1f),
    id("RVBAR_EL1", 0xc601),
    special("ISR_EL1", 0xc608, Special::Isr, Rw::Ro),
    // RAS (N8): stored, and no deferred error ever sets it.
    stored("DISR_EL1", 0xc609, 0, ALL).needs(Extensions::RAS),
    stored("CONTEXTIDR_EL1", 0xc681, 0, ALL),
    stored("TPIDR_EL1", 0xc684, 0, ALL),
    stored("CNTKCTL_EL1", 0xc708, 0, ALL),
    // --- caches ------------------------------------------------------------
    special("CCSIDR_EL1", 0xc800, Special::Ccsidr, Rw::Ro),
    id("CLIDR_EL1", 0xc801).reset(0x0a20_0023),
    id("AIDR_EL1", 0xc807),
    stored("CSSELR_EL1", 0xd000, 0, 0xf),
    id("CTR_EL0", 0xd801)
        .reset(0x8444_8004)
        .el0(Rw::Ro, Gate::Uct),
    special("DCZID_EL0", 0xd807, Special::Dczid, Rw::Ro).el0(Rw::Ro, Gate::Open),
    // --- PSTATE and FP -------------------------------------------------------
    special("NZCV", 0xda10, Special::Nzcv, Rw::Rw).el0(Rw::Rw, Gate::Open),
    special("DAIF", 0xda11, Special::Daif, Rw::Rw).el0(Rw::Rw, Gate::Uma),
    special("FPCR", 0xda20, Special::Fpcr, Rw::Rw).el0(Rw::Rw, Gate::Open),
    special("FPSR", 0xda21, Special::Fpsr, Rw::Rw).el0(Rw::Rw, Gate::Open),
    special("DIT", 0xda15, Special::Dit, Rw::Rw)
        .el0(Rw::Rw, Gate::Open)
        .requires(DIT),
    special("SSBS", 0xda16, Special::Ssbs, Rw::Rw)
        .el0(Rw::Rw, Gate::Open)
        .requires(SSBS2),
    // --- LORegions (N2): no region and no descriptor (LORID_EL1 is 0), so
    // the four registers read as zero and ignore a write, as the leaders
    // answer (`tests/qemu-neoverse-n1-sysregs.txt`, `ones=0`).
    stored("LORSA_EL1", 0xc520, 0, 0).requires(LO),
    stored("LOREA_EL1", 0xc521, 0, 0).requires(LO),
    stored("LORN_EL1", 0xc522, 0, 0).requires(LO),
    stored("LORC_EL1", 0xc523, 0, 0).requires(LO),
    id("LORID_EL1", 0xc527).requires(LO),
    // --- thread registers ----------------------------------------------------
    stored("TPIDR_EL0", 0xde82, 0, ALL).el0(Rw::Rw, Gate::Open),
    stored("TPIDRRO_EL0", 0xde83, 0, ALL).el0(Rw::Ro, Gate::Open),
    // --- the generic timer ---------------------------------------------------
    stored("CNTFRQ_EL0", 0xdf00, 62_500_000, ALL).el0(Rw::Ro, Gate::AnyCounter),
    special("CNTPCT_EL0", 0xdf01, Special::Counter, Rw::Ro).el0(Rw::Ro, Gate::PhysicalCounter),
    special("CNTVCT_EL0", 0xdf02, Special::Counter, Rw::Ro).el0(Rw::Ro, Gate::VirtualCounter),
    special(
        "CNTP_TVAL_EL0",
        0xdf10,
        Special::TimerValue(timer::PHYSICAL),
        Rw::Rw,
    )
    .el0(Rw::Rw, Gate::PhysicalTimer),
    special(
        "CNTP_CTL_EL0",
        0xdf11,
        Special::TimerControl(timer::PHYSICAL),
        Rw::Rw,
    )
    .el0(Rw::Rw, Gate::PhysicalTimer),
    special(
        "CNTP_CVAL_EL0",
        0xdf12,
        Special::TimerCompare(timer::PHYSICAL),
        Rw::Rw,
    )
    .el0(Rw::Rw, Gate::PhysicalTimer),
    special(
        "CNTV_TVAL_EL0",
        0xdf18,
        Special::TimerValue(timer::VIRTUAL),
        Rw::Rw,
    )
    .el0(Rw::Rw, Gate::VirtualTimer),
    special(
        "CNTV_CTL_EL0",
        0xdf19,
        Special::TimerControl(timer::VIRTUAL),
        Rw::Rw,
    )
    .el0(Rw::Rw, Gate::VirtualTimer),
    special(
        "CNTV_CVAL_EL0",
        0xdf1a,
        Special::TimerCompare(timer::VIRTUAL),
        Rw::Rw,
    )
    .el0(Rw::Rw, Gate::VirtualTimer),
    // --- EL2 (E3 of phase asahi): only a model with EL2 has these rows, and
    // only EL2 reaches them. The control registers of EL2 have their layout
    // with HCR_EL2.E2H set, which this CPU always has (E1 of phase asahi).
    stored("VPIDR_EL2", 0xe000, 0, 0xffff_ffff).at_el2(),
    stored("VMPIDR_EL2", 0xe005, 0x8000_0000, 0xff_41ff_ffff).at_el2(),
    stored("SCTLR_EL2", 0xe080, 0x00c5_0838, 0xf3ff_f01f_ffff_ffff).at_el2(),
    stored("ACTLR_EL2", 0xe081, 0, 0).at_el2(),
    hcr(),
    stored("MDCR_EL2", 0xe089, 0, MDCR_EL2_MASK).at_el2(),
    // TCPAC, TTA and FPEN: the layout with E2H set. No SVE, SME or AMU.
    stored("CPTR_EL2", 0xe08a, 0, 0x9030_0000).at_el2(),
    // T0 to T15 but T4 and T14: no AArch32 at EL1 makes them do nothing.
    stored("HSTR_EL2", 0xe08b, 0, 0xbfef).at_el2(),
    stored("HACR_EL2", 0xe08f, 0, 0).at_el2(),
    stored("TTBR0_EL2", 0xe100, 0, ALL).at_el2(),
    stored("TTBR1_EL2", 0xe101, 0, ALL).at_el2(),
    stored("TCR_EL2", 0xe102, 0, ALL).at_el2(),
    // Stage 2 is stored until E9 of phase asahi acts on it.
    stored("VTTBR_EL2", 0xe108, 0, ALL).at_el2(),
    stored("VTCR_EL2", 0xe10a, 0x8000_0000, VTCR_EL2_MASK).at_el2(),
    stored("SPSR_EL2", 0xe200, 0, ALL).at_el2(),
    stored("ELR_EL2", 0xe201, 0, ALL).at_el2(),
    special("SP_EL1", 0xe208, Special::SpEl1, Rw::Rw).at_el2(),
    stored("AFSR0_EL2", 0xe288, 0, 0).at_el2(),
    stored("AFSR1_EL2", 0xe289, 0, 0).at_el2(),
    stored("ESR_EL2", 0xe290, 0, ALL).at_el2(),
    stored("FAR_EL2", 0xe300, 0, ALL).at_el2(),
    stored("HPFAR_EL2", 0xe304, 0, HPFAR_EL2_MASK).at_el2(),
    stored("MAIR_EL2", 0xe510, 0, ALL).at_el2(),
    stored("AMAIR_EL2", 0xe518, 0, 0).at_el2(),
    stored("VBAR_EL2", 0xe600, 0, !0x1f).at_el2(),
    id("RVBAR_EL2", 0xe601).at_el2(),
    // No GICv3 CPU interface: the hypervisor control of its virtual
    // interface reads as zero, which Linux's AIC driver reads at EL2 (E3 of
    // phase asahi).
    stored("ICH_HCR_EL2", 0xe658, 0, 0).at_el2(),
    // The registers of a GICv3 virtual CPU interface that a hypervisor
    // saves and restores for its guest, on a model with that interface
    // (`Extensions::GICV3_VCPU`, E9 of phase asahi): KVM of a Linux at
    // EL2 reads and writes them at every entry of a guest. Stored; no
    // virtual interrupt comes from a list register, and ICH_HCR_EL2 reads
    // zero (above): the interface is not enabled.
    stored("ICC_SRE_EL1", encoding(3, 0, 12, 12, 5), ICC_SRE_RAO, 0).needs(Extensions::GICV3_VCPU),
    stored("ICC_SRE_EL2", encoding(3, 4, 12, 9, 5), ICC_SRE_RAO | 8, 8)
        .at_el2()
        .needs(Extensions::GICV3_VCPU),
    stored("ICH_AP0R0_EL2", encoding(3, 4, 12, 8, 0), 0, 0xffff_ffff)
        .at_el2()
        .needs(Extensions::GICV3_VCPU),
    stored("ICH_AP1R0_EL2", encoding(3, 4, 12, 9, 0), 0, 0xffff_ffff)
        .at_el2()
        .needs(Extensions::GICV3_VCPU),
    id("ICH_VTR_EL2", encoding(3, 4, 12, 11, 1))
        .reset(ICH_VTR)
        .at_el2()
        .needs(Extensions::GICV3_VCPU),
    id("ICH_MISR_EL2", encoding(3, 4, 12, 11, 2))
        .at_el2()
        .needs(Extensions::GICV3_VCPU),
    id("ICH_EISR_EL2", encoding(3, 4, 12, 11, 3))
        .at_el2()
        .needs(Extensions::GICV3_VCPU),
    special(
        "ICH_ELRSR_EL2",
        encoding(3, 4, 12, 11, 5),
        Special::IchElrsr,
        Rw::Ro,
    )
    .at_el2()
    .needs(Extensions::GICV3_VCPU),
    stored("ICH_VMCR_EL2", encoding(3, 4, 12, 11, 7), 0, 0xfffc_021f)
        .at_el2()
        .needs(Extensions::GICV3_VCPU),
    stored("ICH_LR0_EL2", encoding(3, 4, 12, 12, 0), 0, ALL)
        .at_el2()
        .needs(Extensions::GICV3_VCPU),
    stored("ICH_LR1_EL2", encoding(3, 4, 12, 12, 1), 0, ALL)
        .at_el2()
        .needs(Extensions::GICV3_VCPU),
    stored("ICH_LR2_EL2", encoding(3, 4, 12, 12, 2), 0, ALL)
        .at_el2()
        .needs(Extensions::GICV3_VCPU),
    stored("ICH_LR3_EL2", encoding(3, 4, 12, 12, 3), 0, ALL)
        .at_el2()
        .needs(Extensions::GICV3_VCPU),
    stored("CONTEXTIDR_EL2", 0xe681, 0, 0xffff_ffff).at_el2(),
    stored("TPIDR_EL2", 0xe682, 0, ALL).at_el2(),
    // Stored until E9 of phase asahi: with E2H and TGE set the virtual
    // counter of EL2 and EL0 has no offset.
    stored("CNTVOFF_EL2", 0xe703, 0, ALL).at_el2(),
    stored("CNTHCTL_EL2", 0xe708, 0, CNTHCTL_EL2_MASK).at_el2(),
    special(
        "CNTHP_TVAL_EL2",
        0xe710,
        Special::TimerValue(timer::HYP_PHYSICAL),
        Rw::Rw,
    )
    .at_el2(),
    special(
        "CNTHP_CTL_EL2",
        0xe711,
        Special::TimerControl(timer::HYP_PHYSICAL),
        Rw::Rw,
    )
    .at_el2(),
    special(
        "CNTHP_CVAL_EL2",
        0xe712,
        Special::TimerCompare(timer::HYP_PHYSICAL),
        Rw::Rw,
    )
    .at_el2(),
    special(
        "CNTHV_TVAL_EL2",
        0xe718,
        Special::TimerValue(timer::HYP_VIRTUAL),
        Rw::Rw,
    )
    .at_el2(),
    special(
        "CNTHV_CTL_EL2",
        0xe719,
        Special::TimerControl(timer::HYP_VIRTUAL),
        Rw::Rw,
    )
    .at_el2(),
    special(
        "CNTHV_CVAL_EL2",
        0xe71a,
        Special::TimerCompare(timer::HYP_VIRTUAL),
        Rw::Rw,
    )
    .at_el2(),
    // The names of EL1 and EL0 registers that EL2 reaches them by while
    // E2H is set (E4 of phase asahi): `ALIASES` says which.
    alias("SCTLR_EL12", 0xe880),
    alias("CPACR_EL12", 0xe882),
    alias("TTBR0_EL12", 0xe900),
    alias("TTBR1_EL12", 0xe901),
    alias("TCR_EL12", 0xe902),
    alias("SPSR_EL12", 0xea00),
    alias("ELR_EL12", 0xea01),
    alias("AFSR0_EL12", 0xea88),
    alias("AFSR1_EL12", 0xea89),
    alias("ESR_EL12", 0xea90),
    alias("FAR_EL12", 0xeb00),
    alias("MAIR_EL12", 0xed10),
    alias("AMAIR_EL12", 0xed18),
    alias("VBAR_EL12", 0xee00),
    alias("CONTEXTIDR_EL12", 0xee81),
    alias("CNTKCTL_EL12", 0xef08),
    alias("CNTP_TVAL_EL02", 0xef10),
    alias("CNTP_CTL_EL02", 0xef11),
    alias("CNTP_CVAL_EL02", 0xef12),
    alias("CNTV_TVAL_EL02", 0xef18),
    alias("CNTV_CTL_EL02", 0xef19),
    alias("CNTV_CVAL_EL02", 0xef1a),
    // --- the PMU: rows so that an access is known by name ---------------------
    absent("PMINTENSET_EL1", 0xc4f1, PMU),
    absent("PMINTENCLR_EL1", 0xc4f2, PMU),
    absent("PMCR_EL0", 0xdce0, PMU),
    absent("PMCNTENSET_EL0", 0xdce1, PMU),
    absent("PMCNTENCLR_EL0", 0xdce2, PMU),
    absent("PMOVSCLR_EL0", 0xdce3, PMU),
    absent("PMSWINC_EL0", 0xdce4, PMU),
    absent("PMSELR_EL0", 0xdce5, PMU),
    absent("PMCEID0_EL0", 0xdce6, PMU),
    absent("PMCEID1_EL0", 0xdce7, PMU),
    absent("PMCCNTR_EL0", 0xdce8, PMU),
    absent("PMXEVTYPER_EL0", 0xdce9, PMU),
    absent("PMXEVCNTR_EL0", 0xdcea, PMU),
    absent("PMUSERENR_EL0", 0xdcf0, PMU),
    absent("PMOVSSET_EL0", 0xdcf3, PMU),
    absent("PMEVCNTR0_EL0", 0xdf40, PMU),
    absent("PMEVCNTR1_EL0", 0xdf41, PMU),
    absent("PMEVCNTR2_EL0", 0xdf42, PMU),
    absent("PMEVCNTR3_EL0", 0xdf43, PMU),
    absent("PMEVCNTR4_EL0", 0xdf44, PMU),
    absent("PMEVCNTR5_EL0", 0xdf45, PMU),
    absent("PMEVTYPER0_EL0", 0xdf60, PMU),
    absent("PMEVTYPER1_EL0", 0xdf61, PMU),
    absent("PMEVTYPER2_EL0", 0xdf62, PMU),
    absent("PMEVTYPER3_EL0", 0xdf63, PMU),
    absent("PMEVTYPER4_EL0", 0xdf64, PMU),
    absent("PMEVTYPER5_EL0", 0xdf65, PMU),
    absent("PMCCFILTR_EL0", 0xdf7f, PMU),
];

/// The count of rows, which is the count of stored words.
pub const COUNT: usize = ROWS.len();

// `find` holds a row number in a byte.
const _: () = assert!(COUNT < 255);

const fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut at = 0;
    while at < a.len() {
        if a[at] != b[at] {
            return false;
        }
        at += 1;
    }
    true
}

/// The index of the row `name`, or `COUNT` when the table has none.
pub const fn position(name: &str) -> usize {
    let mut at = 0;
    while at < ROWS.len() {
        if same(ROWS[at].name, name) {
            return at;
        }
        at += 1;
    }
    COUNT
}

/// The index of the row `name`. A name without a row fails the build where
/// this is a constant.
pub const fn index(name: &str) -> usize {
    let at = position(name);
    assert!(at < COUNT, "the table has no row of that name");
    at
}

/// The rows that the core itself reads and writes.
pub mod reg {
    use super::index;
    pub const SCTLR_EL1: usize = index("SCTLR_EL1");
    pub const TTBR0_EL1: usize = index("TTBR0_EL1");
    pub const TTBR1_EL1: usize = index("TTBR1_EL1");
    pub const TCR_EL1: usize = index("TCR_EL1");
    pub const MAIR_EL1: usize = index("MAIR_EL1");
    pub const PAR_EL1: usize = index("PAR_EL1");
    pub const CPACR_EL1: usize = index("CPACR_EL1");
    pub const SPSR_EL1: usize = index("SPSR_EL1");
    pub const ELR_EL1: usize = index("ELR_EL1");
    pub const ESR_EL1: usize = index("ESR_EL1");
    pub const FAR_EL1: usize = index("FAR_EL1");
    pub const VBAR_EL1: usize = index("VBAR_EL1");
    pub const CNTKCTL_EL1: usize = index("CNTKCTL_EL1");
    pub const MDSCR_EL1: usize = index("MDSCR_EL1");
    pub const OSLSR_EL1: usize = index("OSLSR_EL1");
    pub const CSSELR_EL1: usize = index("CSSELR_EL1");
    pub const MPIDR_EL1: usize = index("MPIDR_EL1");
    pub const DBGCLAIMCLR_EL1: usize = index("DBGCLAIMCLR_EL1");
    pub const ID_RESERVED: usize = index(super::ID_RESERVED);
    pub const RVBAR_EL1: usize = index("RVBAR_EL1");
    pub const HCR_EL2: usize = index("HCR_EL2");
    pub const SCTLR_EL2: usize = index("SCTLR_EL2");
    pub const CPTR_EL2: usize = index("CPTR_EL2");
    pub const TTBR0_EL2: usize = index("TTBR0_EL2");
    pub const TTBR1_EL2: usize = index("TTBR1_EL2");
    pub const TCR_EL2: usize = index("TCR_EL2");
    pub const MAIR_EL2: usize = index("MAIR_EL2");
    pub const SPSR_EL2: usize = index("SPSR_EL2");
    pub const ELR_EL2: usize = index("ELR_EL2");
    pub const ESR_EL2: usize = index("ESR_EL2");
    pub const FAR_EL2: usize = index("FAR_EL2");
    pub const VBAR_EL2: usize = index("VBAR_EL2");
    pub const CNTHCTL_EL2: usize = index("CNTHCTL_EL2");
    pub const HPFAR_EL2: usize = index("HPFAR_EL2");
    pub const VTTBR_EL2: usize = index("VTTBR_EL2");
    pub const VTCR_EL2: usize = index("VTCR_EL2");
    pub const CNTVOFF_EL2: usize = index("CNTVOFF_EL2");
    pub const VPIDR_EL2: usize = index("VPIDR_EL2");
    pub const VMPIDR_EL2: usize = index("VMPIDR_EL2");
    pub const MDCR_EL2: usize = index("MDCR_EL2");
    pub const MIDR_EL1: usize = index("MIDR_EL1");
    pub const CNTVCT_EL0: usize = index("CNTVCT_EL0");
}

/// E4 of phase asahi: the registers of EL1 and EL0 whose name reaches a
/// register of EL2 in an access of EL2 while HCR_EL2.E2H is set, which it
/// always is on a model with EL2. The timers of EL0 are reached so from
/// EL0 too while HCR_EL2.TGE is set.
pub const E2H_PAIRS: [(&str, &str); 22] = [
    ("SCTLR_EL1", "SCTLR_EL2"),
    ("CPACR_EL1", "CPTR_EL2"),
    ("TTBR0_EL1", "TTBR0_EL2"),
    ("TTBR1_EL1", "TTBR1_EL2"),
    ("TCR_EL1", "TCR_EL2"),
    ("SPSR_EL1", "SPSR_EL2"),
    ("ELR_EL1", "ELR_EL2"),
    ("AFSR0_EL1", "AFSR0_EL2"),
    ("AFSR1_EL1", "AFSR1_EL2"),
    ("ESR_EL1", "ESR_EL2"),
    ("FAR_EL1", "FAR_EL2"),
    ("MAIR_EL1", "MAIR_EL2"),
    ("AMAIR_EL1", "AMAIR_EL2"),
    ("VBAR_EL1", "VBAR_EL2"),
    ("CONTEXTIDR_EL1", "CONTEXTIDR_EL2"),
    ("CNTKCTL_EL1", "CNTHCTL_EL2"),
    ("CNTP_TVAL_EL0", "CNTHP_TVAL_EL2"),
    ("CNTP_CTL_EL0", "CNTHP_CTL_EL2"),
    ("CNTP_CVAL_EL0", "CNTHP_CVAL_EL2"),
    ("CNTV_TVAL_EL0", "CNTHV_TVAL_EL2"),
    ("CNTV_CTL_EL0", "CNTHV_CTL_EL2"),
    ("CNTV_CVAL_EL0", "CNTHV_CVAL_EL2"),
];

/// The place in `E2H_PAIRS` of its first timer: the pairs from there on are
/// the timers of EL0, and none before it is one. The build fails when a
/// change of the table moves them.
pub const TIMER_PAIRS: usize = 16;
const _: () = {
    let mut at = 0;
    while at < E2H_PAIRS.len() {
        let timer = same(E2H_PAIRS[at].0, "CNTP_TVAL_EL0")
            || same(E2H_PAIRS[at].0, "CNTP_CTL_EL0")
            || same(E2H_PAIRS[at].0, "CNTP_CVAL_EL0")
            || same(E2H_PAIRS[at].0, "CNTV_TVAL_EL0")
            || same(E2H_PAIRS[at].0, "CNTV_CTL_EL0")
            || same(E2H_PAIRS[at].0, "CNTV_CVAL_EL0");
        assert!(timer == (at >= TIMER_PAIRS), "the timers close E2H_PAIRS");
        at += 1;
    }
};

/// E4 of phase asahi: the names `_EL12` and `_EL02`, by which EL2 reaches
/// the registers of EL1 and EL0 that `E2H_PAIRS` takes their own names
/// from.
pub const ALIASES: [(&str, &str); 22] = [
    ("SCTLR_EL12", "SCTLR_EL1"),
    ("CPACR_EL12", "CPACR_EL1"),
    ("TTBR0_EL12", "TTBR0_EL1"),
    ("TTBR1_EL12", "TTBR1_EL1"),
    ("TCR_EL12", "TCR_EL1"),
    ("SPSR_EL12", "SPSR_EL1"),
    ("ELR_EL12", "ELR_EL1"),
    ("AFSR0_EL12", "AFSR0_EL1"),
    ("AFSR1_EL12", "AFSR1_EL1"),
    ("ESR_EL12", "ESR_EL1"),
    ("FAR_EL12", "FAR_EL1"),
    ("MAIR_EL12", "MAIR_EL1"),
    ("AMAIR_EL12", "AMAIR_EL1"),
    ("VBAR_EL12", "VBAR_EL1"),
    ("CONTEXTIDR_EL12", "CONTEXTIDR_EL1"),
    ("CNTKCTL_EL12", "CNTKCTL_EL1"),
    ("CNTP_TVAL_EL02", "CNTP_TVAL_EL0"),
    ("CNTP_CTL_EL02", "CNTP_CTL_EL0"),
    ("CNTP_CVAL_EL02", "CNTP_CVAL_EL0"),
    ("CNTV_TVAL_EL02", "CNTV_TVAL_EL0"),
    ("CNTV_CTL_EL02", "CNTV_CTL_EL0"),
    ("CNTV_CVAL_EL02", "CNTV_CVAL_EL0"),
];

/// The row that an access of EL2 by the name of each row reaches.
const REDIRECT_EL2: [u8; COUNT] = {
    let mut table = [0u8; COUNT];
    let mut at = 0;
    while at < COUNT {
        table[at] = at as u8;
        at += 1;
    }
    let mut at = 0;
    while at < E2H_PAIRS.len() {
        table[index(E2H_PAIRS[at].0)] = index(E2H_PAIRS[at].1) as u8;
        table[index(ALIASES[at].0)] = index(ALIASES[at].1) as u8;
        at += 1;
    }
    table
};

/// The row that an access of EL0 by the name of each row reaches while
/// HCR_EL2.TGE is set: the timers of EL2 for those of EL0.
const REDIRECT_HOST_EL0: [u8; COUNT] = {
    let mut table = [0u8; COUNT];
    let mut at = 0;
    while at < COUNT {
        table[at] = at as u8;
        at += 1;
    }
    let mut at = TIMER_PAIRS;
    while at < E2H_PAIRS.len() {
        table[index(E2H_PAIRS[at].0)] = index(E2H_PAIRS[at].1) as u8;
        at += 1;
    }
    table
};

/// The row that an access by the name of `row` reaches in `state`, which
/// `check` let through (E4 of phase asahi). The row itself on a model
/// without EL2 and at EL1.
#[inline]
pub fn redirect(row: usize, state: &State) -> usize {
    match state.context.el {
        2 => usize::from(REDIRECT_EL2[row]),
        0 if state.host() => usize::from(REDIRECT_HOST_EL0[row]),
        // A guest reads VPIDR_EL2 and VMPIDR_EL2 by the names MIDR_EL1 and
        // MPIDR_EL1 (E9 of phase asahi).
        _ if state.context.guest && row == reg::MIDR_EL1 => reg::VPIDR_EL2,
        _ if state.context.guest && row == reg::MPIDR_EL1 => reg::VMPIDR_EL2,
        _ => row,
    }
}

/// The row that an `MRS` or `MSR` at the level `el` by the name of `row`
/// reaches where that does not depend on HCR_EL2: at EL1 and EL2.
pub fn redirect_at(row: usize, el: u8) -> usize {
    if el == 2 {
        usize::from(REDIRECT_EL2[row])
    } else {
        row
    }
}

/// Bits of SCTLR_EL1 that the core acts on.
pub mod sctlr {
    pub const M: u64 = 1;
    pub const A: u64 = 1 << 1;
    pub const WXN: u64 = 1 << 19;
    /// The bits that a translation depends on.
    pub const TRANSLATION: u64 = M | A | WXN;
    pub const UMA: u64 = 1 << 9;
    pub const DZE: u64 = 1 << 14;
    pub const UCT: u64 = 1 << 15;
    pub const UCI: u64 = 1 << 26;
    pub const NTWI: u64 = 1 << 16;
    pub const NTWE: u64 = 1 << 18;
    /// The value of PSTATE.SSBS at an exception entry (phase-aarch64-v8x
    /// N13).
    pub const DSSBS: u64 = 1 << 44;
    /// nAA (LSE2, N10): an ordered load or store that is not aligned to
    /// its size and leaves its 16 bytes does not fault either.
    pub const NAA: u64 = 1 << 6;
    /// EnRCTX (SPECRES, N14): EL0 runs `CFP`, `DVP` and `CPP`.
    pub const ENRCTX: u64 = 1 << 10;
    /// SPAN (PAN, N1): clear, an exception taken to EL1 sets PSTATE.PAN.
    pub const SPAN: u64 = 1 << 23;
    /// BT0 and BT1 (BTI, N16): set, `PACIASP` and `PACIBSP` at EL0 or at
    /// EL1 are not compatible with PSTATE.BTYPE 3.
    pub const BT0: u64 = 1 << 35;
    pub const BT1: u64 = 1 << 36;
}

/// The system features of Armv8.1 to v8.5 that a CPU model has besides its
/// instruction sets (section N of phase-aarch64-v8x): what a model names
/// in its ID registers, it has. The bits are ours.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Extensions(pub u32);

impl Extensions {
    pub const NONE: Self = Self(0);
    /// N1, v8.1: PSTATE.PAN, `MSR PAN`, SCTLR_EL1.SPAN.
    pub const PAN: Self = Self(1);
    /// N1, v8.2: `AT S1E1RP` and `AT S1E1WP`.
    pub const PAN2: Self = Self(1 << 1);
    /// N3: TCR_EL1.HPD0 and HPD1.
    pub const HPDS: Self = Self(1 << 2);
    /// N6: PSTATE.UAO.
    pub const UAO: Self = Self(1 << 3);
    /// N7: `DC CVAP`.
    pub const DPB: Self = Self(1 << 4);
    /// N7: `DC CVADP`.
    pub const DPB2: Self = Self(1 << 5);
    /// N8: `ESB`, ERRIDR_EL1, DISR_EL1.
    pub const RAS: Self = Self(1 << 6);
    /// N10: the unaligned ordered loads and stores, SCTLR_EL1.nAA.
    pub const LSE2: Self = Self(1 << 7);
    /// N11: the outer-shareable forms of `TLBI`.
    pub const TLBI_OS: Self = Self(1 << 8);
    /// N11: the range forms of `TLBI`.
    pub const TLBI_RANGE: Self = Self(1 << 9);
    /// N12: an access to the ID space that is not allowed traps.
    pub const IDS: Self = Self(1 << 10);
    /// N14: `CFP`, `DVP` and `CPP`.
    pub const SPECRES: Self = Self(1 << 11);
    /// N15: TCR_EL1.E0PD0 and E0PD1.
    pub const E0PD: Self = Self(1 << 12);
    /// E1 to E8 of phase asahi: EL2 with VHE, HCR_EL2.E2H always set, the
    /// registers of EL2, the regime EL2&0 and the timers of EL2. No stage 2
    /// and no traps of a hypervisor (E9).
    pub const EL2: Self = Self(1 << 13);
    /// N16 of phase-aarch64-v8x (card Y14): PSTATE.BTYPE, the GP bit of a
    /// stage 1 descriptor, the check at the first instruction after `BR`
    /// and `BLR`, SCTLR_EL1.BT0 and BT1, and the Branch Target exception.
    pub const BTI: Self = Self(1 << 14);
    /// SPRR and GXF of the Apple cores (phase asahi N21, N22, card Z18):
    /// the permission registers of the walk, the guarded levels, `genter`,
    /// `gexit` and `at_as1elx` (`crate::gxf`). Only with EL2.
    pub const GXF: Self = Self(1 << 15);
    /// E9 of phase asahi: the registers of a GICv3 virtual CPU interface
    /// that a hypervisor saves and restores (ICH_*_EL2, ICC_SRE_EL1 and
    /// ICC_SRE_EL2), stored, as the Apple M1 has them beside its AIC.
    pub const GICV3_VCPU: Self = Self(1 << 16);
    /// A5f of phase asahi (card #2974): AMX, the matrix instructions of the
    /// Apple cores, their state and their control registers (`crate::amx`).
    pub const AMX: Self = Self(1 << 17);
    /// A5d of phase asahi (card #3485): `wkdmc` and `wkdmd`, the page
    /// compression of the Apple cores (`crate::wkdm`).
    pub const WKDM: Self = Self(1 << 18);

    /// Whether every extension of `other` is in `self`.
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// The row of an encoding. `None`: the CPU has no such register.
pub fn find(encoding: u16) -> Option<usize> {
    // The row number plus one of each encoding with op0 of 2 or 3.
    static TABLE: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut table = vec![0u8; 0x8000];
        // op0 3, op1 0, CRn 0, CRm 1 to 7: the ID space reads as zero.
        for encoding in 0xc008..=0xc03fusize {
            table[encoding - 0x8000] = reg::ID_RESERVED as u8 + 1;
        }
        for (at, row) in ROWS.iter().enumerate() {
            if row.name != ID_RESERVED {
                table[usize::from(row.encoding) - 0x8000] = at as u8 + 1;
            }
        }
        table
    });
    let at = *table.get(usize::from(encoding).checked_sub(0x8000)?)?;
    (at != 0).then(|| usize::from(at) - 1)
}

/// The name of an encoding for a log line: the names of the LLVM tables, or
/// the generic form `S<op0>_<op1>_C<n>_C<m>_<op2>`.
pub fn name(encoding: u16) -> String {
    let names: Vec<&str> = crate::generated::sysreg::SYSREGS
        .iter()
        .filter(|register| register.encoding == encoding)
        .map(|register| register.name)
        .collect();
    if names.is_empty() {
        format!(
            "S{}_{}_C{}_C{}_{}",
            encoding >> 14,
            (encoding >> 11) & 7,
            (encoding >> 7) & 15,
            (encoding >> 3) & 15,
            encoding & 7
        )
    } else {
        names.join("/")
    }
}

/// The identity of a CPU (DESIGN.md A8): what its ID registers say, and the
/// reset value of any other stored row that differs from the table. A
/// machine picks one, and the M1 will bring its own.
#[derive(Debug, PartialEq, Eq)]
pub struct CpuModel {
    pub name: &'static str,
    /// Row name and reset value, for the rows that differ from the table.
    pub resets: &'static [(&'static str, u64)],
    /// CCSIDR_EL1 by the value of CSSELR_EL1.
    pub ccsidr: [u64; 16],
    /// The instruction sets that the decoder matches for this CPU (E1 of
    /// phase-aarch64-v8x). They hold the base set, `Features::SET_3D`.
    pub features: Features,
    /// The system features of section N that the model has.
    pub extensions: Extensions,
    /// The PAC function of pointer authentication (3d:A2, card Y13): the
    /// model picks it, because the Apple cores have an IMPLEMENTATION
    /// DEFINED one. `None`: the model has no pointer authentication.
    pub pac: Option<crate::helpers::pauth::PacFunction>,
}

/// The cache geometry that QEMU's `cortex-a53` reports (the `ccsidr` lines
/// of the probe file), which the 3d CPU keeps: a data and an instruction
/// cache at level 1, and a unified cache at level 2.
const CCSIDR: [u64; 16] = {
    let mut values = [0; 16];
    values[0] = 0x700f_e01a;
    values[1] = 0x203f_e002;
    values[2] = 0x707f_e07a;
    values
};

/// The CPU of phase 3d (G2): Armv8.0-A with CRC32, AES, SHA1 and SHA2, a 4K
/// granule, EL0 and EL1 in AArch64 only, and no PMU. Its values are the
/// reset values of the table.
pub static V8_0: CpuModel = CpuModel {
    name: "vmlab-v8.0",
    resets: &[],
    ccsidr: CCSIDR,
    features: Features::SET_3D,
    extensions: Extensions::NONE,
    pac: None,
};

/// The system features of `vmlab-v8.5` (card Y6): the rows of section N
/// of phase-aarch64-v8x marked yes that are not instruction sets, but N2,
/// N9 and N13, which come with card Y3.
pub const V8_5_EXTENSIONS: Extensions = Extensions(
    Extensions::PAN.0
        | Extensions::PAN2.0
        | Extensions::HPDS.0
        | Extensions::UAO.0
        | Extensions::DPB.0
        | Extensions::DPB2.0
        | Extensions::RAS.0
        | Extensions::LSE2.0
        | Extensions::TLBI_OS.0
        | Extensions::TLBI_RANGE.0
        | Extensions::IDS.0
        | Extensions::SPECRES.0
        | Extensions::E0PD.0,
);

/// The second CPU (B2 of phase-aarch64-v8x, MQ2): `vmlab-v8.0` and the
/// sets of Armv8.1 to v8.5 that the cards of that design turn on one by
/// one. A card that adds a set adds its `Features` here and sets its ID
/// field in `resets`, and no ID field is set before the lockstep of its set
/// passes. Card Y3 adds LOR, LRCPC, LRCPC2, FlagM, FlagM2, SB, DIT and
/// SSBS. Card Y4 adds the LSE atomics. Card Y6 put in the system features
/// of section N (`V8_5_EXTENSIONS`) and their ID fields:
///
/// - ID_AA64PFR0_EL1: RAS 1 (the bits 31 to 28).
/// - ID_AA64ISAR0_EL1: TLB 2, the outer-shareable and the range forms (63
///   to 56 hold 0x02).
/// - ID_AA64ISAR1_EL1: DPB 2 (3 to 0), SPECRES 1 (43 to 40).
/// - ID_AA64MMFR1_EL1: HPDS 1 (15 to 12), PAN 2 (23 to 20).
/// - ID_AA64MMFR2_EL1: UAO 1 (7 to 4), AT 1 for LSE2 (35 to 32), IDS 1 (39
///   to 36), E0PD 1 (63 to 60).
///
/// Card Y8 turned on half precision (I4), FHM (I5), RDM (I2), DotProd
/// (I6), SHA3 and SHA512 (I7), JSCVT (I8), FCMA (I9) and FRINTTS (I14):
/// FP and AdvSIMD 1 in `ID_AA64PFR0_EL1`, RDM, SHA2 2, SHA3, DP and FHM in
/// `ID_AA64ISAR0_EL1`, JSCVT, FCMA and FRINTTS in `ID_AA64ISAR1_EL1`.
///
/// Card Y7 turned on the 16K granule (K2): TGran16 1 in
/// `ID_AA64MMFR0_EL1`.
///
/// A vmlab machine asks for it with `cpu_model = "vmlab-v8.5"` (Q1 O1,
/// card Y9), which reaches the `virt` machine as the `cpu_model` of its
/// description.
pub static V8_5: CpuModel = CpuModel {
    name: "vmlab-v8.5",
    resets: &[
        // EL0 and EL1 in AArch64, FP and AdvSIMD 1 (half precision, Y8),
        // DIT 1 (Y3) and RAS 1 (Y6).
        ("ID_AA64PFR0_EL1", 0x0001_0000_1011_0011),
        // SSBS 2: PSTATE.SSBS with `MSR` and `MRS` of it.
        ("ID_AA64PFR1_EL1", 0x20),
        // AES, PMULL, SHA1 and CRC32 of `vmlab-v8.0`; SHA2 2 (SHA512),
        // RDM, SHA3, DP and FHM (Y8); TS 2: FlagM and FlagM2 (Y3); Atomic
        // 2: the LSE atomics (Y4); TLB 2 (Y6).
        ("ID_AA64ISAR0_EL1", 0x0221_1001_1021_2120),
        // LRCPC 2 (`LDAPR`, `LDAPUR`, `STLUR`) and SB 1 (Y3); SPECRES 1 and
        // DPB 2 (Y6); JSCVT, FCMA and FRINTTS (Y8).
        ("ID_AA64ISAR1_EL1", 0x0111_0021_1002),
        // LO 1: the LORegions registers and `LDLAR`, `STLLR`; HPDS 1, PAN 2.
        ("ID_AA64MMFR1_EL1", 0x0021_1000),
        ("ID_AA64MMFR2_EL1", 0x1000_0011_0000_0010),
        // TGran16 1 beside the 4K granule (K2, card Y7): TGran4 0, TGran64
        // 15 (no 64K, which no model says), 16 bits of ASID and 40 bits of
        // physical address, as `vmlab-v8.0`. No LPA2: at 16K and 48 bits
        // of input a walk has four levels and blocks of 32 MiB at level 2.
        ("ID_AA64MMFR0_EL1", 0x0f10_0022),
    ],
    ccsidr: CCSIDR,
    features: Features(
        Features::SET_3D.0
            | Features::SET_LOR.0
            | Features::SET_RCPC.0
            | Features::SET_RCPC2.0
            | Features::SET_FLAGM.0
            | Features::SET_FLAGM2.0
            | Features::SET_SB.0
            | Features::SET_LSE.0
            | Y8_SETS.0,
    ),
    extensions: V8_5_EXTENSIONS,
    pac: None,
};

/// `vmlab-v8.5` with EL2 and VHE (card Z4 of phase asahi, E3 to E8): the
/// CPU that the lockstep of the group `el2` runs our core as, and the base
/// of the Apple M1's model. HCR_EL2.E2H is always set (E1). No stage 2 and
/// no traps of a hypervisor yet (E9). No machine uses it yet.
///
/// - ID_AA64PFR0_EL1: EL2 1, AArch64 only (the bits 11 to 8).
/// - ID_AA64MMFR1_EL1: VH 1 (the bits 11 to 8).
/// - ID_AA64MMFR0_EL1: PARange 6, 52 bits of physical address, as QEMU's
///   `max` (its probe file): with the MMU off an address above 40 bits is
///   then an external abort on both sides of the lockstep, not an address
///   size fault on ours alone (the lockstep of the group `el2`). The walks
///   of the lockstep stay at 40 bits of output, and no descriptor of LPA
///   exists. The M1 brings its own size with its model (Z3).
pub static V8_5_EL2: CpuModel = CpuModel {
    name: "vmlab-v8.5-el2",
    resets: &[
        ("ID_AA64PFR0_EL1", 0x0001_0000_1011_0111),
        ("ID_AA64PFR1_EL1", 0x20),
        ("ID_AA64ISAR0_EL1", 0x0221_1001_1021_2120),
        ("ID_AA64ISAR1_EL1", 0x0111_0021_1002),
        ("ID_AA64MMFR1_EL1", 0x0021_1100),
        ("ID_AA64MMFR2_EL1", 0x1000_0011_0000_0010),
        ("ID_AA64MMFR0_EL1", 0x0f10_0026),
    ],
    ccsidr: CCSIDR,
    features: V8_5.features,
    extensions: V8_5_EXTENSIONS.with(Extensions::EL2),
    pac: None,
};

/// `vmlab-v8.5` with pointer authentication (I16, card Y13): the field of
/// Q2, which stays off in `vmlab-v8.5` until the operator turns it on from
/// the measured cost on a boot. The PAC function is QARMA5, as QEMU's `max`
/// with `pauth-qarma5=on` has it (M2c), and the field says FEAT_PAuth,
/// PAuth2, FPAC and FPACCOMBINE, as there:
///
/// - ID_AA64ISAR1_EL1: APA 5 (the bits 7 to 4) and GPA 1 (27 to 24), beside
///   the fields of `vmlab-v8.5`.
///
/// A machine description names it `vmlab-v8.5-pauth`. vmlab offers no lab
/// file value for it (Q1 O1 named two models).
pub static V8_5_PAUTH: CpuModel = CpuModel {
    name: "vmlab-v8.5-pauth",
    resets: &[
        ("ID_AA64PFR0_EL1", 0x0001_0000_1011_0011),
        ("ID_AA64PFR1_EL1", 0x20),
        ("ID_AA64ISAR0_EL1", 0x0221_1001_1021_2120),
        ("ID_AA64ISAR1_EL1", 0x0111_0121_1052),
        ("ID_AA64MMFR1_EL1", 0x0021_1000),
        ("ID_AA64MMFR2_EL1", 0x1000_0011_0000_0010),
        ("ID_AA64MMFR0_EL1", 0x0f10_0022),
    ],
    ccsidr: CCSIDR,
    features: V8_5.features.union(Features::SET_PAUTH),
    extensions: V8_5_EXTENSIONS,
    pac: Some(crate::helpers::pauth::PacFunction::Qarma5),
};

/// The ID registers of `apple-m1` that both of its core types share (card
/// Z3 of phase asahi, C2): those of `vmlab-v8.5`, whose sets and system
/// features are the feature line that Linux prints on an M1 (C3), with
/// pointer authentication since card Z22 (C4, N30): API 1 and GPI 1 in
/// `ID_AA64ISAR1_EL1` (the bits 11 to 8 and 31 to 28), FEAT_PAuth with an
/// IMPLEMENTATION DEFINED algorithm and no PAuth2 or FPAC, which Linux
/// prints as `paca` and `pacg`. The algorithm of the real chip is Apple's
/// and is not documented (X1): the model computes a function of ours,
/// `helpers::pauth::folded_multiply`, and a guest cannot tell, since it
/// makes and checks its codes on the same CPU (C4). Not QARMA5: in software
/// it doubled the boot of a Fedora kernel, which signs nearly every return
/// address (card Z22, F3). An ASID has 8 bits (card #3408): Linux on a Mac
/// mini M1 prints an ASID allocator of 256 entries, and OpenBSD does not
/// print `ASID16` on an M1. No open text lists the ID register
/// values of an M1 (C2), so each other field that the line does not show is
/// ours: 40 bits of physical address, the debug
/// counts and the cache type of the table. `AIDR_EL1` (W1, "System
/// Registers") has the page compression (bit 1, card #3485), AMX (bit 4,
/// card #2974) and GXF (bit 16, m1n1's `AIDR_EL1_GXF`, card Z18): no
/// `MUL53`, no state retention across a deep WFI, no TSO bit, no APFLG and
/// no PSRV, which is what this model has (A5, C8). EL2 with VHE is in the model and
/// in the identification (card Z5, E1): EL2 1 in `ID_AA64PFR0_EL1` and VH 1
/// in `ID_AA64MMFR1_EL1`, with HCR_EL2.E2H reading as one, as Linux says of
/// these CPUs (`el2_setup.h`).
const APPLE_M1_RESETS: [(&str, u64); 8] = [
    ("ID_AA64PFR0_EL1", 0x0001_0000_1011_0111),
    ("ID_AA64PFR1_EL1", 0x20),
    ("ID_AA64ISAR0_EL1", 0x0221_1001_1021_2120),
    ("ID_AA64ISAR1_EL1", 0x0111_1021_1102),
    ("ID_AA64MMFR1_EL1", 0x0021_1100),
    ("ID_AA64MMFR2_EL1", 0x1000_0011_0000_0010),
    ("ID_AA64MMFR0_EL1", 0x0f10_0002),
    (
        "AIDR_EL1",
        crate::gxf::AIDR_GXF | crate::amx::AIDR_AMX | crate::wkdm::AIDR_WKDM,
    ),
];

/// `APPLE_M1_RESETS` and the `MIDR_EL1` of a core type.
const fn apple_m1_resets(midr: u64) -> [(&'static str, u64); 9] {
    let mut resets = [("MIDR_EL1", midr); 9];
    let mut at = 0;
    while at < APPLE_M1_RESETS.len() {
        resets[at + 1] = APPLE_M1_RESETS[at];
        at += 1;
    }
    resets
}

const APPLE_M1_ICESTORM_RESETS: [(&str, u64); 9] = apple_m1_resets(0x611f_0221);
const APPLE_M1_FIRESTORM_RESETS: [(&str, u64); 9] = apple_m1_resets(0x611f_0231);

/// The cache geometry of an M1 core with 64-byte lines (C1): the sizes
/// that Apple publishes for each core type, with ways that are ours.
/// Icestorm: a data cache of 64 KiB (8 ways), an instruction cache of 128
/// KiB (8 ways) and the E cluster's level 2 of 4 MiB (16 ways).
const CCSIDR_ICESTORM: [u64; 16] = {
    let mut values = [0; 16];
    values[0] = 0x700f_e03a;
    values[1] = 0x201f_e03a;
    values[2] = 0x71ff_e07a;
    values
};

/// Firestorm: a data cache of 128 KiB (8 ways), an instruction cache of
/// 192 KiB (6 ways) and the P cluster's level 2 of 12 MiB (12 ways).
const CCSIDR_FIRESTORM: [u64; 16] = {
    let mut values = [0; 16];
    values[0] = 0x701f_e03a;
    values[1] = 0x203f_e02a;
    values[2] = 0x77ff_e05a;
    values
};

/// The CPU model `apple-m1` (card Z3 of phase asahi, C1 to C3), in its two
/// core types: the Icestorm cores of the E cluster, part 0x22, and the
/// Firestorm cores of the P cluster, part 0x23, both of implementer 0x61
/// (W1). The variant and the revision of `MIDR_EL1` are 1 and 1, ours (no
/// open text gives them; m1n1 picks its per-core setup by the part and
/// this revision). The two differ in `MIDR_EL1`, in the cache geometry and
/// in the Apple registers that the machine adds (the HID and EHID rows);
/// the decoder and the lifters are the same. A machine gives each vCPU the
/// model of its core. Not in `MODELS`: only the Apple M1 machine has it.
pub static APPLE_M1_ICESTORM: CpuModel = CpuModel {
    name: "apple-m1",
    resets: &APPLE_M1_ICESTORM_RESETS,
    ccsidr: CCSIDR_ICESTORM,
    features: V8_5.features.union(Features::SET_PAUTH),
    extensions: V8_5_EXTENSIONS
        .with(Extensions::EL2)
        .with(Extensions::GXF)
        .with(Extensions::AMX)
        .with(Extensions::WKDM)
        .with(Extensions::GICV3_VCPU),
    pac: Some(crate::helpers::pauth::PacFunction::FoldedMultiply),
};

/// The Firestorm core of `apple-m1`.
pub static APPLE_M1_FIRESTORM: CpuModel = CpuModel {
    name: "apple-m1",
    resets: &APPLE_M1_FIRESTORM_RESETS,
    ccsidr: CCSIDR_FIRESTORM,
    features: V8_5.features.union(Features::SET_PAUTH),
    extensions: V8_5_EXTENSIONS
        .with(Extensions::EL2)
        .with(Extensions::GXF)
        .with(Extensions::AMX)
        .with(Extensions::WKDM)
        .with(Extensions::GICV3_VCPU),
    pac: Some(crate::helpers::pauth::PacFunction::FoldedMultiply),
};

/// The sets of card Y8 (phase-aarch64-v8x L4 to L8).
pub const Y8_SETS: Features = Features::SET_FP16
    .union(Features::SET_FHM)
    .union(Features::SET_RDM)
    .union(Features::SET_DOTPROD)
    .union(Features::SET_SHA3)
    .union(Features::SET_JSCVT)
    .union(Features::SET_FCMA)
    .union(Features::SET_FRINT);

/// The sets of card Y8 that QEMU's `neoverse-n1` has (M2d): it leads them
/// (T1).
pub const Y8_SETS_NEOVERSE_N1: Features = Features::SET_FP16
    .union(Features::SET_RDM)
    .union(Features::SET_DOTPROD);

/// `vmlab-v8.5` with BTI (N16 of phase-aarch64-v8x, card Y14, Q3): the
/// field BT 1 in ID_AA64PFR1_EL1 beside SSBS 2. By the answer to Q3 BTI
/// is not in `vmlab-v8.5`: this model carries it, for the lockstep, the
/// tests and the measurement of its cost on a boot, until the operator
/// decides whether the field is turned on in `vmlab-v8.5`. vmlab's
/// `cpu_model` does not name it; a machine description and the bench can.
pub static V8_5_BTI: CpuModel = CpuModel {
    name: "vmlab-v8.5-bti",
    resets: &[
        ("ID_AA64PFR0_EL1", 0x0001_0000_1011_0011),
        // BT 1 (the bits 3 to 0) and SSBS 2.
        ("ID_AA64PFR1_EL1", 0x21),
        ("ID_AA64ISAR0_EL1", 0x0221_1001_1021_2120),
        ("ID_AA64ISAR1_EL1", 0x0111_0021_1002),
        ("ID_AA64MMFR1_EL1", 0x0021_1000),
        ("ID_AA64MMFR2_EL1", 0x1000_0011_0000_0010),
        ("ID_AA64MMFR0_EL1", 0x0f10_0022),
    ],
    ccsidr: CCSIDR,
    features: V8_5.features,
    extensions: V8_5_EXTENSIONS.with(Extensions::BTI),
    pac: None,
};

/// The CPU models that a machine description can name (B3).
pub static MODELS: [&CpuModel; 4] = [&V8_0, &V8_5, &V8_5_PAUTH, &V8_5_BTI];

/// The model of that name, from `MODELS`.
pub fn model_named(name: &str) -> Option<&'static CpuModel> {
    MODELS.iter().copied().find(|model| model.name == name)
}

/// The system registers of one CPU.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct System {
    /// One word per row of `ROWS`. A row that is not `Stored` leaves its
    /// word unused.
    pub regs: [u64; COUNT],
    /// The physical timer, the virtual timer, and on a model with EL2 the
    /// physical and the virtual timer of EL2 (`timer::PHYSICAL` to
    /// `timer::HYP_VIRTUAL`).
    pub timers: [Timer; timer::COUNT],
    pub model: &'static CpuModel,
}

impl System {
    pub fn reset(model: &'static CpuModel) -> Self {
        let mut regs = [0; COUNT];
        for (word, row) in regs.iter_mut().zip(ROWS) {
            *word = row.reset;
        }
        for (name, value) in model.resets {
            let at = position(name);
            assert!(at < COUNT, "the CPU model names the unknown row {name}");
            regs[at] = *value;
        }
        // VPIDR_EL2 and VMPIDR_EL2 reset to MIDR_EL1 and MPIDR_EL1, as on
        // QEMU's `max` (the probe `tests/qemu-max-el2-sysregs.txt`).
        if model.extensions.contains(Extensions::EL2) {
            regs[reg::VPIDR_EL2] = regs[reg::MIDR_EL1];
            regs[reg::VMPIDR_EL2] = regs[reg::MPIDR_EL1];
        }
        Self {
            regs,
            timers: [Timer::default(); timer::COUNT],
            model,
        }
    }
}

/// Why an access does not happen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Denied {
    /// The Undefined Instruction exception.
    Undefined,
    /// A trapped system instruction: exception class 0x18 with the ISS of
    /// the access.
    Trapped,
    /// FP is disabled for this level: exception class 0x07.
    Fp,
    /// A bit of EL2 traps the access of a guest at EL1 or EL0 to EL2: the
    /// class 0x18 there (E9 of phase asahi).
    TrappedEl2,
}

/// What the registers read that is not in the state of the CPU.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Environment {
    /// The count of the system counter.
    pub count: u64,
    pub irq: bool,
    pub fiq: bool,
}

fn gate_open(gate: Gate, state: &State) -> bool {
    // The controls of the regime that EL0 runs in: those of EL2 while
    // HCR_EL2.TGE is set (E4 of phase asahi).
    let sctlr = state.sctlr();
    let cntkctl = state.cntkctl();
    match gate {
        Gate::Open => true,
        Gate::Uma => sctlr & sctlr::UMA != 0,
        Gate::Uct => sctlr & sctlr::UCT != 0,
        Gate::PhysicalCounter => cntkctl & 1 != 0,
        Gate::VirtualCounter => cntkctl & 2 != 0,
        Gate::AnyCounter => cntkctl & 3 != 0,
        Gate::VirtualTimer => cntkctl & (1 << 8) != 0,
        Gate::PhysicalTimer => cntkctl & (1 << 9) != 0,
        // With TGE set MDCR_EL2.TDE acts as set, and with it TDA: EL0's
        // access to the debug channel traps to EL2 (the lockstep of the
        // group `el2`, card Z4 of phase asahi).
        Gate::Dcc => !state.host() && state.system.regs[reg::MDSCR_EL1] & (1 << 12) == 0,
    }
}

/// Whether the level of `state` may read or write the row.
pub fn check(row: usize, write: bool, state: &State) -> Result<(), Denied> {
    let row = &ROWS[row];
    let extensions = state.system.model.extensions;
    if matches!(row.kind, Kind::Absent(_))
        || !extensions.contains(row.needs)
        || row
            .requires
            .is_some_and(|field| !field.holds(&state.system))
    {
        return Err(Denied::Undefined);
    }
    // RVBAR_EL1 exists where EL1 is the highest level only: with EL2 it
    // is RVBAR_EL2 (the probe `tests/qemu-max-el2-sysregs.txt`).
    if std::ptr::eq(row, &ROWS[reg::RVBAR_EL1]) && extensions.contains(Extensions::EL2) {
        return Err(Denied::Undefined);
    }
    let el0 = state.context.el == 0;
    let access = match state.context.el {
        0 => row.el0,
        1 => row.el1,
        _ => row.el2,
    };
    if !access.allows(write) {
        // IDS (N12): an `MRS` of the ID space that EL0 may not make traps
        // to EL1 as a system instruction, where an Armv8.0 CPU takes it as
        // undefined. QEMU's `max` does so for every encoding of the space,
        // and not for an `MSR` (its probe file).
        if el0 && !write && id_space(row.encoding) && extensions.contains(Extensions::IDS) {
            return Err(Denied::Trapped);
        }
        return Err(Denied::Undefined);
    }
    if el0 && !gate_open(row.gate, state) {
        return Err(Denied::Trapped);
    }
    if state.context.guest && hyp_traps(row.encoding, write, state) {
        return Err(Denied::TrappedEl2);
    }
    match row.kind {
        Kind::Special(Special::Fpcr | Special::Fpsr) if !state.context.fp => Err(Denied::Fp),
        // SP_EL0 is not a register of its own while it is the stack pointer.
        Kind::Special(Special::SpEl0) if !state.context.sp_sel => Err(Denied::Undefined),
        _ => Ok(()),
    }
}

/// The registers that HCR_EL2.TVM traps the writes of, and TRVM the
/// reads of, at EL1: the controls of the memory of EL1 (E9 of phase
/// asahi).
const VM_CONTROLS: [u16; 11] = [
    encoding(3, 0, 1, 0, 0),  // SCTLR_EL1
    encoding(3, 0, 2, 0, 0),  // TTBR0_EL1
    encoding(3, 0, 2, 0, 1),  // TTBR1_EL1
    encoding(3, 0, 2, 0, 2),  // TCR_EL1
    encoding(3, 0, 5, 1, 0),  // AFSR0_EL1
    encoding(3, 0, 5, 1, 1),  // AFSR1_EL1
    encoding(3, 0, 5, 2, 0),  // ESR_EL1
    encoding(3, 0, 6, 0, 0),  // FAR_EL1
    encoding(3, 0, 10, 2, 0), // MAIR_EL1
    encoding(3, 0, 10, 3, 0), // AMAIR_EL1
    encoding(3, 0, 13, 0, 1), // CONTEXTIDR_EL1
];

/// The registers of HCR_EL2.TID2 (CTR_EL0, and CCSIDR_EL1, CCSIDR2_EL1,
/// CLIDR_EL1 and CSSELR_EL1), TID1 (REVIDR_EL1, AIDR_EL1) and TACR
/// (ACTLR_EL1), and CPACR_EL1, which CPTR_EL2.TCPAC traps.
const CTR_EL0: u16 = encoding(3, 3, 0, 0, 1);
const CACHE_IDS: [u16; 4] = [
    encoding(3, 1, 0, 0, 0), // CCSIDR_EL1
    encoding(3, 1, 0, 0, 2), // CCSIDR2_EL1
    encoding(3, 1, 0, 0, 1), // CLIDR_EL1
    encoding(3, 2, 0, 0, 0), // CSSELR_EL1
];
const REVIDR_EL1: u16 = encoding(3, 0, 0, 0, 6);
const AIDR_EL1: u16 = encoding(3, 1, 0, 0, 7);
const ACTLR_EL1: u16 = encoding(3, 0, 1, 0, 1);
const CPACR_EL1: u16 = encoding(3, 0, 1, 0, 2);
/// The physical counter and timer of EL1 and EL0, which CNTHCTL_EL2 with
/// E2H set traps by EL1PCTEN (bit 10) and EL1PTEN (bit 11).
const CNTPCT_EL0: u16 = encoding(3, 3, 14, 0, 1);
const CNTP_TIMER: [u16; 3] = [
    encoding(3, 3, 14, 2, 0), // CNTP_TVAL_EL0
    encoding(3, 3, 14, 2, 1), // CNTP_CTL_EL0
    encoding(3, 3, 14, 2, 2), // CNTP_CVAL_EL0
];
/// The OS lock and power-down registers, which MDCR_EL2.TDOSA traps:
/// OSLAR_EL1, OSLSR_EL1, OSDLR_EL1 and DBGPRCR_EL1. TDA traps the other
/// debug registers (op0 2).
const OS_DEBUG: [u16; 4] = [
    encoding(2, 0, 1, 0, 4),
    encoding(2, 0, 1, 1, 4),
    encoding(2, 0, 1, 3, 4),
    encoding(2, 0, 1, 4, 4),
];

/// Whether a bit of EL2 traps an `MRS` (or an `MSR`, `write`) of
/// `encoding` by a guest at EL1 or EL0 to EL2 (E9 of phase asahi). The
/// caller has checked that the level is a guest's (`Context::guest`): a
/// model with EL2, at EL1, or at EL0 with HCR_EL2.TGE clear.
///
/// HCR_EL2: TVM and TRVM (the controls of the memory), TID1, TID2 and TID3
/// (the ID registers), TACR (ACTLR_EL1), TIDCP (the registers of the
/// implementation, op0 3 and CRn 11 or 15) and TLOR (the LORegions
/// registers). MDCR_EL2: TDA and TDOSA (the debug registers). CPTR_EL2:
/// TCPAC (CPACR_EL1). CNTHCTL_EL2: EL1PCTEN and EL1PTEN.
pub fn hyp_traps(encoding: u16, write: bool, state: &State) -> bool {
    let regs = &state.system.regs;
    let hcr = regs[reg::HCR_EL2];
    let el1 = state.context.el == 1;
    let op0 = encoding >> 14;
    let op1 = (encoding >> 11) & 7;
    let crn = (encoding >> 7) & 15;
    let crm = (encoding >> 3) & 15;
    if el1 {
        let vm = if write { HCR_TVM } else { HCR_TRVM };
        if hcr & vm != 0 && VM_CONTROLS.contains(&encoding) {
            return true;
        }
        if !write && hcr & HCR_TID3 != 0 && op0 == 3 && op1 == 0 && crn == 0 && crm != 0 {
            return true;
        }
        if !write && hcr & HCR_TID1 != 0 && (encoding == REVIDR_EL1 || encoding == AIDR_EL1) {
            return true;
        }
        if hcr & HCR_TID2 != 0 && CACHE_IDS.contains(&encoding) {
            return true;
        }
        if hcr & HCR_TACR != 0 && encoding == ACTLR_EL1 {
            return true;
        }
        if hcr & HCR_TIDCP != 0 && op0 == 3 && (crn == 11 || crn == 15) {
            return true;
        }
        if hcr & HCR_TLOR != 0 && op0 == 3 && op1 == 0 && crn == 10 && crm == 4 {
            return true;
        }
        if regs[reg::CPTR_EL2] & (1 << 31) != 0 && encoding == CPACR_EL1 {
            return true;
        }
    }
    if hcr & HCR_TID2 != 0 && encoding == CTR_EL0 {
        return true;
    }
    if op0 == 2 {
        let mdcr = regs[reg::MDCR_EL2];
        let bit = if OS_DEBUG.contains(&encoding) {
            1 << 10
        } else {
            1 << 9
        };
        if mdcr & bit != 0 {
            return true;
        }
    }
    let cnthctl = regs[reg::CNTHCTL_EL2];
    (encoding == CNTPCT_EL0 && cnthctl & (1 << 10) == 0)
        || (CNTP_TIMER.contains(&encoding) && cnthctl & (1 << 11) == 0)
}

/// Whether a bit of EL2 can trap an access of a guest to `encoding`, or
/// the name reaches another register there (MIDR_EL1 and MPIDR_EL1 reach
/// VPIDR_EL2 and VMPIDR_EL2): a lifter leaves such a read to the loop in a
/// guest (`Context::guest`, E9 of phase asahi).
pub fn hyp_trappable(encoding: u16) -> bool {
    let op0 = encoding >> 14;
    let op1 = (encoding >> 11) & 7;
    let crn = (encoding >> 7) & 15;
    let crm = (encoding >> 3) & 15;
    VM_CONTROLS.contains(&encoding)
        || (op0 == 3 && op1 == 0 && crn == 0)
        || encoding == AIDR_EL1
        || CACHE_IDS.contains(&encoding)
        || encoding == CTR_EL0
        || encoding == ACTLR_EL1
        || encoding == CPACR_EL1
        || (op0 == 3 && (crn == 11 || crn == 15))
        || (op0 == 3 && op1 == 0 && crn == 10 && crm == 4)
        || op0 == 2
        || encoding == CNTPCT_EL0
        || CNTP_TIMER.contains(&encoding)
}

/// Whether the encoding is in the ID space: op0 3, op1 0, CRn 0 and CRm 0
/// to 7.
pub const fn id_space(encoding: u16) -> bool {
    encoding & 0xffc0 == 0xc000
}

/// The bits of FPCR and FPSR that a write changes.
pub const FPCR_MASK: u64 = 0x07f7_0000;
pub const FPSR_MASK: u64 = 0xf800_009f;
/// FPCR.FZ16: flush-to-zero of half precision, for a CPU with the
/// half-precision arithmetic of Armv8.2 (I4 of phase-aarch64-v8x).
pub const FPCR_FZ16: u64 = 1 << 19;

/// The bits of FPCR that a write changes on a CPU with the sets
/// `features`: FZ16 with half precision.
pub const fn fpcr_mask(features: Features) -> u64 {
    if features.contains(Features::SET_FP16) {
        FPCR_MASK | FPCR_FZ16
    } else {
        FPCR_MASK
    }
}

/// The value that `MRS` of the row gives. The access is checked already.
pub fn read(row: usize, state: &State, environment: &Environment) -> u64 {
    let system = &state.system;
    let Kind::Special(what) = ROWS[row].kind else {
        return system.regs[row];
    };
    match what {
        Special::Nzcv => u64::from(state.nzcv()) << 28,
        Special::Daif => u64::from(state.daif) << 6,
        Special::CurrentEl => u64::from(state.context.el) << 2,
        Special::SpSel => u64::from(state.context.sp_sel),
        Special::Fpcr => u64::from(state.fpcr()),
        Special::Fpsr => u64::from(state.fpsr()),
        Special::SpEl0 => state.slots[crate::state::slot::SP_EL0] as u64,
        // Blocks of 64 bytes. DZP: DC ZVA is not allowed at this level.
        Special::Dczid => {
            let prohibited = state.context.el == 0 && state.sctlr() & sctlr::DZE == 0;
            4 | u64::from(prohibited) << 4
        }
        Special::Ccsidr => system.model.ccsidr[(system.regs[reg::CSSELR_EL1] & 15) as usize],
        // In a guest, the line that HCR_EL2.IMO or FMO routes to EL2 shows
        // as the virtual one (E9 of phase asahi).
        Special::Isr if state.context.guest => {
            let hcr = system.regs[reg::HCR_EL2];
            let (virq, vfiq) = crate::exception::virtual_lines(state);
            let irq = if hcr & HCR_IMO != 0 {
                virq
            } else {
                environment.irq
            };
            let fiq = if hcr & HCR_FMO != 0 {
                vfiq
            } else {
                environment.fiq
            };
            u64::from(irq) << 7 | u64::from(fiq) << 6
        }
        Special::Isr => u64::from(environment.irq) << 7 | u64::from(environment.fiq) << 6,
        Special::Oslar => 0,
        Special::ClaimSet => 0xff,
        Special::ClaimClear => system.regs[reg::DBGCLAIMCLR_EL1],
        // CNTVCT_EL0 counts CNTVOFF_EL2 behind outside the regime of EL2
        // (E9 of phase asahi).
        Special::Counter if row == reg::CNTVCT_EL0 && !state.host() => {
            environment.count.wrapping_sub(state.virtual_offset())
        }
        Special::Counter => environment.count,
        Special::TimerControl(which) => system.timers[usize::from(which)].control(timer::count_of(
            which,
            environment.count,
            state.virtual_offset(),
        )),
        Special::TimerCompare(which) => system.timers[usize::from(which)].compare,
        Special::TimerValue(which) => system.timers[usize::from(which)].value(timer::count_of(
            which,
            environment.count,
            state.virtual_offset(),
        )),
        Special::Pan => u64::from(state.pan) << 22,
        Special::Uao => u64::from(state.uao) << 23,
        Special::Dit => u64::from(state.dit) << 24,
        Special::Ssbs => u64::from(state.ssbs) << 12,
        Special::SpEl1 => state.slots[crate::state::slot::SP_EL1] as u64,
        Special::IchElrsr => (0..ICH_LIST_REGISTERS)
            .filter(|n| system.regs[index("ICH_LR0_EL2") + n] >> 62 == 0)
            .fold(0, |bits, n| bits | 1 << n),
        // `redirect` took the access to the register of the name.
        Special::Alias => unreachable!("an access of an alias is redirected first"),
    }
}

/// `MSR` of the row. The access is checked already.
pub fn write(row: usize, state: &mut State, environment: &Environment, value: u64) {
    let info = &ROWS[row];
    let Kind::Special(what) = info.kind else {
        let old = state.system.regs[row];
        let value = info.hook.map_or(value, |hook| hook(value));
        state.system.regs[row] = (old & !info.mask) | (value & info.mask);
        return;
    };
    match what {
        Special::Nzcv => state.set_nzcv((value >> 28) as u8 & 15),
        Special::Daif => state.daif = (value >> 6) as u8 & 15,
        Special::SpSel => state.context.sp_sel = value & 1 != 0,
        Special::Fpcr => state.set_fpcr((value & fpcr_mask(state.system.model.features)) as u32),
        Special::Fpsr => state.set_fpsr((value & FPSR_MASK) as u32),
        Special::SpEl0 => state.slots[crate::state::slot::SP_EL0] = value.into(),
        Special::Oslar => {
            let locked = &mut state.system.regs[reg::OSLSR_EL1];
            *locked = (*locked & !2) | (value & 1) << 1;
        }
        Special::ClaimSet => state.system.regs[reg::DBGCLAIMCLR_EL1] |= value & 0xff,
        Special::ClaimClear => state.system.regs[reg::DBGCLAIMCLR_EL1] &= !value,
        Special::TimerControl(which) => state.system.timers[usize::from(which)].set_control(value),
        Special::TimerCompare(which) => state.system.timers[usize::from(which)].compare = value,
        Special::TimerValue(which) => {
            let count = timer::count_of(which, environment.count, state.virtual_offset());
            state.system.timers[usize::from(which)].set_value(count, value);
        }
        // The caller refreshes the context and tells the TLB.
        Special::Pan => state.pan = value & (1 << 22) != 0,
        Special::Uao => state.uao = value & (1 << 23) != 0,
        Special::Dit => state.dit = value >> 24 & 1 != 0,
        Special::Ssbs => state.ssbs = value >> 12 & 1 != 0,
        Special::SpEl1 => state.slots[crate::state::slot::SP_EL1] = value.into(),
        Special::Alias => unreachable!("an access of an alias is redirected first"),
        Special::CurrentEl
        | Special::Dczid
        | Special::Ccsidr
        | Special::Isr
        | Special::Counter
        | Special::IchElrsr => {}
    }
}

/// The row whose stored word an `MRS` of the name `row` reads at the level
/// `el`, where the read is that and nothing else: no control bit decides it,
/// and nothing is computed. A lifter then reads the word inside the block
/// (`stored::source`). A name that only some models have (`Row::needs`,
/// `Row::requires`) is never read so, since the lifter does not know the
/// model and the trap checks it. The names of EL2 are, at EL2, which only a
/// model with them reaches.
pub fn reads_stored(row: usize, el: u8) -> Option<usize> {
    stored_row(row, el, false)
}

/// The row whose stored word an `MSR` of the name `row` changes at the level
/// `el`, under the rule of `reads_stored`. What else follows from the write,
/// the caller knows (`stored::target`).
pub fn writes_stored(row: usize, el: u8) -> Option<usize> {
    stored_row(row, el, true)
}

fn stored_row(row: usize, el: u8, write: bool) -> Option<usize> {
    let info = &ROWS[row];
    let access = match el {
        0 => info.el0,
        1 => info.el1,
        _ => info.el2,
    };
    // At EL2 a name can reach another register (E4 of phase asahi).
    let target = redirect_at(row, el);
    let known = info.needs == Extensions::NONE || (el == 2 && info.needs == Extensions::EL2);
    (ROWS[target].kind == Kind::Stored
        // RVBAR_EL1 is undefined on a model with EL2 (`check`).
        && row != reg::RVBAR_EL1
        && known
        && info.requires.is_none()
        && access.allows(write)
        && (el != 0 || info.gate == Gate::Open))
        .then_some(target)
}

/// The word of a row as a snapshot, a debugger and the lockstep see it,
/// without the access rules and without what a read computes: the stored
/// word, the compare value of a timer, its two control bits, SP_EL0.
pub fn peek(state: &State, row: usize) -> u64 {
    match ROWS[row].kind {
        Kind::Special(Special::TimerCompare(which)) => {
            state.system.timers[usize::from(which)].compare
        }
        Kind::Special(Special::TimerControl(which)) => {
            u64::from(state.system.timers[usize::from(which)].control)
        }
        Kind::Special(Special::SpEl0) => state.slots[crate::state::slot::SP_EL0] as u64,
        Kind::Special(Special::SpEl1) => state.slots[crate::state::slot::SP_EL1] as u64,
        Kind::Special(Special::Pan) => u64::from(state.pan) << 22,
        Kind::Special(Special::Uao) => u64::from(state.uao) << 23,
        _ => state.system.regs[row],
    }
}

/// Set the word that `peek` gives. The caller refreshes the context.
pub fn poke(state: &mut State, row: usize, value: u64) {
    match ROWS[row].kind {
        Kind::Special(Special::TimerCompare(which)) => {
            state.system.timers[usize::from(which)].compare = value;
        }
        Kind::Special(Special::TimerControl(which)) => {
            state.system.timers[usize::from(which)].set_control(value);
        }
        Kind::Special(Special::SpEl0) => state.slots[crate::state::slot::SP_EL0] = value.into(),
        Kind::Special(Special::SpEl1) => state.slots[crate::state::slot::SP_EL1] = value.into(),
        Kind::Special(Special::Pan) => {
            state.pan =
                value & (1 << 22) != 0 && state.system.model.extensions.contains(Extensions::PAN);
        }
        Kind::Special(Special::Uao) => {
            state.uao =
                value & (1 << 23) != 0 && state.system.model.extensions.contains(Extensions::UAO);
        }
        _ => state.system.regs[row] = value,
    }
}

/// The ISS of a trapped `MRS` or `MSR` (exception class 0x18).
pub fn trap_iss(encoding: u16, rt: u32, write: bool) -> u32 {
    let encoding = u32::from(encoding);
    let (op0, op1, crn, crm, op2) = (
        encoding >> 14,
        (encoding >> 11) & 7,
        (encoding >> 7) & 15,
        (encoding >> 3) & 15,
        encoding & 7,
    );
    op0 << 20 | op2 << 17 | op1 << 14 | crn << 10 | (rt & 31) << 5 | crm << 1 | u32::from(!write)
}

/// A row where QEMU's `cortex-a53` and the 3d CPU differ by decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Difference {
    pub name: &'static str,
    /// What QEMU reads at EL1 after its reset. `None`: QEMU has the register
    /// and we do not, or the other way.
    pub qemu: Option<u64>,
    pub why: &'static str,
}

const NO_AARCH32: &str = "no AArch32 at any level (G2): its ID registers read as zero";
const A53: &str = "an IMPLEMENTATION DEFINED register of the Cortex-A53, which the 3d CPU is not";

/// The allow-list of the probe (DESIGN.md O4, G2, V5): every row that reads
/// another value on QEMU's `cortex-a53`, and every register that only one of
/// the two has. The test `the_table_is_what_qemu_answers_outside_the_allow_list`
/// fails on a difference that is not here, and on an entry that is no
/// difference.
pub const QEMU_DIFFERENCES: &[Difference] = &[
    Difference {
        name: "MIDR_EL1",
        qemu: Some(0x410f_d034),
        why: "the 3d CPU is not a Cortex-A53: implementer 0 (software), part 0x3d0",
    },
    Difference {
        name: "REVIDR_EL1",
        qemu: Some(0x100),
        why: "no revision of a Cortex-A53",
    },
    Difference {
        name: "ID_PFR0_EL1",
        qemu: Some(0x131),
        why: NO_AARCH32,
    },
    Difference {
        name: "ID_PFR1_EL1",
        qemu: Some(0x1_0001),
        why: NO_AARCH32,
    },
    Difference {
        name: "ID_DFR0_EL1",
        qemu: Some(0x0300_0006),
        why: NO_AARCH32,
    },
    Difference {
        name: "ID_MMFR0_EL1",
        qemu: Some(0x1010_1105),
        why: NO_AARCH32,
    },
    Difference {
        name: "ID_MMFR1_EL1",
        qemu: Some(0x4000_0000),
        why: NO_AARCH32,
    },
    Difference {
        name: "ID_MMFR2_EL1",
        qemu: Some(0x0126_0000),
        why: NO_AARCH32,
    },
    Difference {
        name: "ID_MMFR3_EL1",
        qemu: Some(0x0210_2211),
        why: NO_AARCH32,
    },
    Difference {
        name: "ID_ISAR0_EL1",
        qemu: Some(0x0210_1110),
        why: NO_AARCH32,
    },
    Difference {
        name: "ID_ISAR1_EL1",
        qemu: Some(0x1311_2111),
        why: NO_AARCH32,
    },
    Difference {
        name: "ID_ISAR2_EL1",
        qemu: Some(0x2123_2042),
        why: NO_AARCH32,
    },
    Difference {
        name: "ID_ISAR3_EL1",
        qemu: Some(0x0111_2131),
        why: NO_AARCH32,
    },
    Difference {
        name: "ID_ISAR4_EL1",
        qemu: Some(0x1_1142),
        why: NO_AARCH32,
    },
    Difference {
        name: "ID_ISAR5_EL1",
        qemu: Some(0x1_1121),
        why: NO_AARCH32,
    },
    Difference {
        name: "MVFR0_EL1",
        qemu: Some(0x1011_0222),
        why: NO_AARCH32,
    },
    Difference {
        name: "MVFR1_EL1",
        qemu: Some(0x1211_1111),
        why: NO_AARCH32,
    },
    Difference {
        name: "MVFR2_EL1",
        qemu: Some(0x43),
        why: NO_AARCH32,
    },
    Difference {
        name: "ID_AA64PFR0_EL1",
        qemu: Some(0x22),
        why: "EL0 and EL1 run AArch64 only (G2): 1 in both fields, where QEMU has 2",
    },
    Difference {
        name: "ID_AA64DFR0_EL1",
        qemu: Some(0x1030_5106),
        why: "no PMU (V5): PMUVer is 0, where QEMU has PMUv3",
    },
    Difference {
        name: "ID_AA64MMFR0_EL1",
        qemu: Some(0x1122),
        why: "a 4K granule only and little-endian only (G2): TGran64 is 0xf, BigEnd and SNSMem are 0",
    },
    Difference {
        name: "RMR_EL1",
        qemu: Some(1),
        why: "no warm reset by the guest: a reset is a request of the machine",
    },
    Difference {
        name: "PMINTENSET_EL1",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMINTENCLR_EL1",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMCR_EL0",
        qemu: Some(0x4103_3000),
        why: PMU,
    },
    Difference {
        name: "PMCNTENSET_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMCNTENCLR_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMOVSCLR_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMSWINC_EL0",
        qemu: None,
        why: PMU,
    },
    Difference {
        name: "PMSELR_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMCEID0_EL0",
        qemu: Some(0x2_0001),
        why: PMU,
    },
    Difference {
        name: "PMCEID1_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMCCNTR_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMXEVTYPER_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMXEVCNTR_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMUSERENR_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMOVSSET_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMEVCNTR0_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMEVCNTR1_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMEVCNTR2_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMEVCNTR3_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMEVCNTR4_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMEVCNTR5_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMEVTYPER0_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMEVTYPER1_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMEVTYPER2_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMEVTYPER3_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMEVTYPER4_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMEVTYPER5_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMCCFILTR_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "S3_1_C11_C0_2",
        qemu: Some(0),
        why: A53,
    },
    Difference {
        name: "S3_1_C11_C0_3",
        qemu: Some(0),
        why: A53,
    },
    Difference {
        name: "S3_1_C15_C0_0",
        qemu: Some(0),
        why: A53,
    },
    Difference {
        name: "S3_1_C15_C2_0",
        qemu: Some(0),
        why: A53,
    },
    Difference {
        name: "S3_1_C15_C2_1",
        qemu: Some(0),
        why: A53,
    },
    Difference {
        name: "S3_1_C15_C2_2",
        qemu: Some(0),
        why: A53,
    },
    Difference {
        name: "S3_1_C15_C2_3",
        qemu: Some(0),
        why: A53,
    },
    Difference {
        name: "S3_1_C15_C3_0",
        qemu: Some(0x0800_0000),
        why: A53,
    },
];

/// The Cortex-A53 of the Raspberry Pi 3 boards of group B1 (phase raspi
/// RK1, RK2, card RC10): the identity that QEMU's `cortex-a53` reports
/// (`MIDR_EL1` and `REVIDR_EL1`; `tests/qemu-cortex-a53-sysregs.txt`, the
/// probe of card C6), and the 3d CPU for everything else. The 3d CPU is
/// QEMU's `cortex-a53` but for its allow-list, whose rows are what the
/// emulator leaves out (EL2, EL3, AArch32, the PMU, the 64K granule and
/// big-endian data) and the identity, which this model puts back. Its cache
/// geometry and its 40 bits of physical address are the A53's already.
pub static CORTEX_A53: CpuModel = CpuModel {
    name: "cortex-a53",
    resets: &[("MIDR_EL1", 0x410f_d034), ("REVIDR_EL1", 0x100)],
    ccsidr: CCSIDR,
    features: Features::SET_3D,
    extensions: Extensions::NONE,
    pac: None,
};

/// The cache geometry of QEMU's `cortex-a72` (`tests/qemu-cortex-a72-sysregs.txt`).
const CCSIDR_A72: [u64; 16] = {
    let mut values = [0; 16];
    values[0] = 0x700f_e01a;
    values[1] = 0x201f_e012;
    values[2] = 0x707f_e07a;
    values
};

/// The Cortex-A72 of the Raspberry Pi 4B (phase raspi RK1, RK2): the
/// identity that QEMU's `cortex-a72` reports (`MIDR_EL1`, `REVIDR_EL1`,
/// `CTR_EL0`, the cache geometry, and 44 bits of physical address in
/// `ID_AA64MMFR0_EL1`, measured with `just tcg-a64-sysprobe` into
/// `tests/qemu-cortex-a72-sysregs.txt`), and the features of the 3d CPU,
/// which are an A72's but for what the emulator leaves out: EL2, EL3,
/// AArch32, the PMU, the 64K granule and big-endian data. The A72 is
/// Armv8.0-A with the same CRC32 and cryptography as the A53 (RK3).
pub static CORTEX_A72: CpuModel = CpuModel {
    name: "cortex-a72",
    resets: &[
        ("MIDR_EL1", 0x410f_d083),
        ("ID_AA64MMFR0_EL1", 0x0f00_0024),
        ("CTR_EL0", 0x8444_c004),
    ],
    ccsidr: CCSIDR_A72,
    features: Features::SET_3D,
    extensions: Extensions::NONE,
    pac: None,
};

/// The cache geometry of QEMU's `cortex-a76` (`tests/qemu-cortex-a76-sysregs.txt`).
const CCSIDR_A76: [u64; 16] = {
    let mut values = [0; 16];
    values[0] = 0x701f_e01a;
    values[1] = 0x201f_e01a;
    values[2] = 0x707f_e03a;
    values
};

/// The Cortex-A76 of the Raspberry Pi 5 (phase raspi RK1, RK2, RK4, card
/// RC14): the ID values that QEMU's `cortex-a76,pmu=off` reports (`just
/// tcg-a64-sysprobe` into `tests/qemu-cortex-a76-sysregs.txt`), less what
/// the emulator leaves out, each named in `A76_DIFFERENCES`: EL2, EL3,
/// AArch32 and the PMU (RK2), the 64K granule and big-endian data, the
/// hardware update of the access and dirty flags, the hardware-use bits of
/// HPDS2, CnP, IESB and the debug architecture of Armv8.2. Its sets are
/// those of `vmlab-v8.5` that the A76 has, Armv8.2 with LRCPC and
/// DotProd: LSE, RDM, half precision, DotProd, LOR and LRCPC (RK4), the
/// sets of QEMU's `neoverse-n1`, which leads their lockstep (card Y8); its
/// system features PAN, UAO, HPDS, DPB and RAS. The PSTATE.SSBS of the
/// A76 is SSBS 1 in `ID_AA64PFR1_EL1`.
pub static CORTEX_A76: CpuModel = CpuModel {
    name: "cortex-a76",
    resets: &[
        ("MIDR_EL1", 0x414f_d0b1),
        // EL0 and EL1 in AArch64 only, FP and AdvSIMD 1 (half precision),
        // RAS 1, CSV2 and CSV3 1.
        ("ID_AA64PFR0_EL1", 0x1100_0000_1011_0011),
        ("ID_AA64PFR1_EL1", 0x10),
        // AES and PMULL, SHA1, SHA2, CRC32, the LSE atomics, RDM, DotProd.
        ("ID_AA64ISAR0_EL1", 0x1000_1021_1120),
        // DPB 1 and LRCPC 1.
        ("ID_AA64ISAR1_EL1", 0x10_0001),
        // TGran16 1 beside the 4K granule, no 64K, 16 bits of ASID and 40
        // bits of physical address, little-endian only.
        ("ID_AA64MMFR0_EL1", 0x0f10_0022),
        // HPDS 1, LO 1, PAN 2.
        ("ID_AA64MMFR1_EL1", 0x0021_1000),
        // UAO 1.
        ("ID_AA64MMFR2_EL1", 0x10),
        ("CLIDR_EL1", 0x8200_0023),
        ("CTR_EL0", 0x8444_c004),
    ],
    ccsidr: CCSIDR_A76,
    features: Features(
        Features::SET_3D.0
            | Features::SET_LOR.0
            | Features::SET_RCPC.0
            | Features::SET_LSE.0
            | Y8_SETS_NEOVERSE_N1.0,
    ),
    extensions: NEOVERSE_N1_EXTENSIONS,
    pac: None,
};

/// Where our `cortex-a76` and QEMU's `cortex-a76,pmu=off` differ, and why
/// (phase raspi RK2, RK4): the allow-list of the test
/// `the_cortex_a76_is_qemus_outside_what_the_emulator_leaves_out`, which
/// fails on a difference that is not here and on an entry that is no
/// difference. `qemu` is what QEMU reads at EL1 after its reset.
pub const A76_DIFFERENCES: &[Difference] = &[
    Difference {
        name: "ID_PFR0_EL1",
        qemu: Some(0x1001_0131),
        why: NO_AARCH32,
    },
    Difference {
        name: "ID_PFR1_EL1",
        qemu: Some(0x1_0000),
        why: NO_AARCH32,
    },
    Difference {
        name: "ID_PFR2_EL1",
        qemu: Some(0x11),
        why: NO_AARCH32,
    },
    Difference {
        name: "ID_DFR0_EL1",
        qemu: Some(0x8),
        why: NO_AARCH32,
    },
    Difference {
        name: "ID_MMFR0_EL1",
        qemu: Some(0x1020_1105),
        why: NO_AARCH32,
    },
    Difference {
        name: "ID_MMFR1_EL1",
        qemu: Some(0x4000_0000),
        why: NO_AARCH32,
    },
    Difference {
        name: "ID_MMFR2_EL1",
        qemu: Some(0x0126_0000),
        why: NO_AARCH32,
    },
    Difference {
        name: "ID_MMFR3_EL1",
        qemu: Some(0x0212_2211),
        why: NO_AARCH32,
    },
    Difference {
        name: "ID_MMFR4_EL1",
        qemu: Some(0x2_1110),
        why: NO_AARCH32,
    },
    Difference {
        name: "ID_ISAR0_EL1",
        qemu: Some(0x0210_1110),
        why: NO_AARCH32,
    },
    Difference {
        name: "ID_ISAR1_EL1",
        qemu: Some(0x1311_2111),
        why: NO_AARCH32,
    },
    Difference {
        name: "ID_ISAR2_EL1",
        qemu: Some(0x2123_2042),
        why: NO_AARCH32,
    },
    Difference {
        name: "ID_ISAR3_EL1",
        qemu: Some(0x0111_2131),
        why: NO_AARCH32,
    },
    Difference {
        name: "ID_ISAR4_EL1",
        qemu: Some(0x1_0142),
        why: NO_AARCH32,
    },
    Difference {
        name: "ID_ISAR5_EL1",
        qemu: Some(0x0101_1121),
        why: NO_AARCH32,
    },
    Difference {
        name: "ID_ISAR6_EL1",
        qemu: Some(0x10),
        why: NO_AARCH32,
    },
    Difference {
        name: "MVFR0_EL1",
        qemu: Some(0x1011_0222),
        why: NO_AARCH32,
    },
    Difference {
        name: "MVFR1_EL1",
        qemu: Some(0x1321_1111),
        why: NO_AARCH32,
    },
    Difference {
        name: "MVFR2_EL1",
        qemu: Some(0x43),
        why: NO_AARCH32,
    },
    Difference {
        name: "ID_AA64PFR0_EL1",
        qemu: Some(0x1100_0000_1011_0012),
        why: "EL0 in AArch64 only (RK2): no AArch32 at EL0",
    },
    Difference {
        name: "ID_AA64DFR0_EL1",
        qemu: Some(0x1030_5008),
        why: "the debug architecture of the 3d CPU, Armv8.0 (DebugVer 6); the A76 has Armv8.2's",
    },
    Difference {
        name: "ID_AA64MMFR0_EL1",
        qemu: Some(0x10_1122),
        why: "the 4K and 16K granules only and little-endian only: TGran64 is 0xf, BigEnd and \
              SNSMem are 0",
    },
    Difference {
        name: "ID_AA64MMFR1_EL1",
        qemu: Some(0x1021_2122),
        why: "no hardware update of the access and dirty flags (HAFDBS 0), HPDS 1 without the \
              hardware-use bits, and no EL2: VMIDBits, VH and XNX are 0",
    },
    Difference {
        name: "ID_AA64MMFR2_EL1",
        qemu: Some(0x1011),
        why: "CnP and IESB are not modelled",
    },
    Difference {
        name: "SCTLR_EL1",
        qemu: Some(0x30c5_0838),
        why: "nTLSMD and LSMAOE, bits of AArch32 at EL0 (RK2), reset to 1 on QEMU and RES0 here",
    },
    Difference {
        name: "SSBS",
        qemu: Some(0),
        why: "`MRS` and `MSR` of SSBS need SSBS 2; the A76 says SSBS 1, which QEMU answers them with",
    },
    Difference {
        name: "RMR_EL1",
        qemu: Some(1),
        why: "no warm reset by the guest: a reset is a request of the machine",
    },
    Difference {
        name: "S3_1_C15_C3_0",
        qemu: Some(0x0800_0000),
        why: "an IMPLEMENTATION DEFINED register of QEMU's Cortex-A cores, which the 3d CPU is not",
    },
    Difference {
        name: "PMCCFILTR_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMCCNTR_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMCEID0_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMCEID1_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMCNTENCLR_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMCNTENSET_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMCR_EL0",
        qemu: Some(0x410b_3000),
        why: PMU,
    },
    Difference {
        name: "PMEVCNTR0_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMEVCNTR1_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMEVCNTR2_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMEVCNTR3_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMEVCNTR4_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMEVCNTR5_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMEVTYPER0_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMEVTYPER1_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMEVTYPER2_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMEVTYPER3_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMEVTYPER4_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMEVTYPER5_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMINTENCLR_EL1",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMINTENSET_EL1",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMOVSCLR_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMOVSSET_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMSELR_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMSWINC_EL0",
        qemu: None,
        why: PMU,
    },
    Difference {
        name: "PMUSERENR_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMXEVCNTR_EL0",
        qemu: Some(0),
        why: PMU,
    },
    Difference {
        name: "PMXEVTYPER_EL0",
        qemu: Some(0),
        why: PMU,
    },
];

/// QEMU's `cortex-a72,pmu=off` as a CPU model: `CORTEX_A72` with the ID
/// values that the emulator leaves out put back (its AArch32 registers, EL0
/// and EL1 in AArch32 too, 44 bits and big-endian in `ID_AA64MMFR0_EL1`).
/// The boot lockstep of the Pi 4B runs our core as this CPU (phase raspi
/// RO2), so that an `MRS` of an ID register agrees with the leader.
pub static QEMU_CORTEX_A72: CpuModel = CpuModel {
    name: "qemu-cortex-a72",
    resets: &[
        ("MIDR_EL1", 0x410f_d083),
        ("ID_PFR0_EL1", 0x131),
        ("ID_PFR1_EL1", 0x1_0001),
        ("ID_DFR0_EL1", 0x6),
        ("ID_MMFR0_EL1", 0x1020_1105),
        ("ID_MMFR1_EL1", 0x4000_0000),
        ("ID_MMFR2_EL1", 0x0126_0000),
        ("ID_MMFR3_EL1", 0x0210_2211),
        ("ID_ISAR0_EL1", 0x0210_1110),
        ("ID_ISAR1_EL1", 0x1311_2111),
        ("ID_ISAR2_EL1", 0x2123_2042),
        ("ID_ISAR3_EL1", 0x0111_2131),
        ("ID_ISAR4_EL1", 0x1_1142),
        ("ID_ISAR5_EL1", 0x1_1121),
        ("MVFR0_EL1", 0x1011_0222),
        ("MVFR1_EL1", 0x1211_1111),
        ("MVFR2_EL1", 0x43),
        ("ID_AA64PFR0_EL1", 0x22),
        ("ID_AA64MMFR0_EL1", 0x1124),
        ("CTR_EL0", 0x8444_c004),
    ],
    ccsidr: CCSIDR_A72,
    features: Features::SET_3D,
    extensions: Extensions::NONE,
    pac: None,
};

/// QEMU's `cortex-a53` as a CPU model: the 3d CPU with the ID values of the
/// allow-list put back. The lockstep runs our core as this CPU, so that an
/// `MRS` of an ID register agrees with the leader.
pub static QEMU_CORTEX_A53: CpuModel = CpuModel {
    name: "qemu-cortex-a53",
    resets: &[
        ("MIDR_EL1", 0x410f_d034),
        ("REVIDR_EL1", 0x100),
        ("ID_PFR0_EL1", 0x131),
        ("ID_PFR1_EL1", 0x1_0001),
        ("ID_DFR0_EL1", 0x0300_0006),
        ("ID_MMFR0_EL1", 0x1010_1105),
        ("ID_MMFR1_EL1", 0x4000_0000),
        ("ID_MMFR2_EL1", 0x0126_0000),
        ("ID_MMFR3_EL1", 0x0210_2211),
        ("ID_ISAR0_EL1", 0x0210_1110),
        ("ID_ISAR1_EL1", 0x1311_2111),
        ("ID_ISAR2_EL1", 0x2123_2042),
        ("ID_ISAR3_EL1", 0x0111_2131),
        ("ID_ISAR4_EL1", 0x1_1142),
        ("ID_ISAR5_EL1", 0x1_1121),
        ("MVFR0_EL1", 0x1011_0222),
        ("MVFR1_EL1", 0x1211_1111),
        ("MVFR2_EL1", 0x43),
        ("ID_AA64PFR0_EL1", 0x22),
        ("ID_AA64DFR0_EL1", 0x1030_5106),
        ("ID_AA64MMFR0_EL1", 0x1122),
    ],
    ccsidr: CCSIDR,
    features: Features::SET_3D,
    extensions: Extensions::NONE,
    pac: None,
};

/// The system features of `QEMU_NEOVERSE_N1`.
pub const NEOVERSE_N1_EXTENSIONS: Extensions = Extensions(
    Extensions::PAN.0
        | Extensions::PAN2.0
        | Extensions::HPDS.0
        | Extensions::UAO.0
        | Extensions::DPB.0
        | Extensions::RAS.0,
);

/// The cache geometry of QEMU's `neoverse-n1` (the `ccsidr` lines of
/// `tests/qemu-neoverse-n1-sysregs.txt`).
const CCSIDR_NEOVERSE_N1: [u64; 16] = {
    let mut values = [0; 16];
    values[0] = 0x701f_e01a;
    values[1] = 0x201f_e01a;
    values[2] = 0x70ff_e03a;
    values
};

/// QEMU's `neoverse-n1` as a CPU model (T1 of phase-aarch64-v8x): the 3d
/// CPU with the ID values that QEMU's CPU reads in the rows of our table,
/// row by row from `just tcg-a64-sysprobe` with `cpu=neoverse-n1`
/// (`tests/qemu-neoverse-n1-sysregs.txt`). QEMU's SCTLR_EL1 resets to
/// 0x30c50838, with nTLSMD and LSMAOE, which the model does not have: it
/// is compared under the mask of the model (T4) and keeps our reset. The
/// lockstep against that leader runs our core as this CPU, so that an
/// `MRS` of an ID register agrees. Its `features` grow with the sets of `V8_5` that this leader
/// has (M2d): LOR and LRCPC since card Y3, LSE since card Y4, half
/// precision, RDM and DotProd since card Y8. Its ID values name SSBS 2 too,
/// which our core has since card Y3. Its `extensions` are those of section
/// N that QEMU's CPU names and `V8_5` has (T1): PAN with `AT S1E1RP`, HPDS,
/// UAO, DPB and RAS, an Armv8.2 CPU.
pub static QEMU_NEOVERSE_N1: CpuModel = CpuModel {
    name: "qemu-neoverse-n1",
    resets: &[
        ("MIDR_EL1", 0x414f_d0c1),
        ("ID_PFR0_EL1", 0x1001_0131),
        ("ID_PFR1_EL1", 0x1_0000),
        ("ID_DFR0_EL1", 0x0400_0008),
        ("ID_MMFR0_EL1", 0x1020_1105),
        ("ID_MMFR1_EL1", 0x4000_0000),
        ("ID_MMFR2_EL1", 0x0126_0000),
        ("ID_MMFR3_EL1", 0x0212_2211),
        ("ID_ISAR0_EL1", 0x0210_1110),
        ("ID_ISAR1_EL1", 0x1311_2111),
        ("ID_ISAR2_EL1", 0x2123_2042),
        ("ID_ISAR3_EL1", 0x0111_2131),
        ("ID_ISAR4_EL1", 0x1_0142),
        ("ID_ISAR5_EL1", 0x0101_1121),
        ("ID_MMFR4_EL1", 0x2_1110),
        ("ID_ISAR6_EL1", 0x10),
        ("MVFR0_EL1", 0x1011_0222),
        ("MVFR1_EL1", 0x1321_1111),
        ("MVFR2_EL1", 0x43),
        ("ID_PFR2_EL1", 0x11),
        ("ID_AA64PFR0_EL1", 0x1100_0000_1011_0012),
        ("ID_AA64PFR1_EL1", 0x20),
        ("ID_AA64DFR0_EL1", 0x1030_5408),
        ("ID_AA64ISAR0_EL1", 0x1000_1021_1120),
        ("ID_AA64ISAR1_EL1", 0x10_0001),
        ("ID_AA64MMFR0_EL1", 0x10_1125),
        ("ID_AA64MMFR1_EL1", 0x1021_2122),
        ("ID_AA64MMFR2_EL1", 0x1011),
        ("CLIDR_EL1", 0x8200_0023),
        ("CTR_EL0", 0x8444_c004),
    ],
    ccsidr: CCSIDR_NEOVERSE_N1,
    features: Features(
        Features::SET_3D.0
            | Features::SET_LOR.0
            | Features::SET_RCPC.0
            | Features::SET_LSE.0
            | Y8_SETS_NEOVERSE_N1.0,
    ),
    extensions: NEOVERSE_N1_EXTENSIONS,
    pac: None,
};

/// The CPU of the walk test against QEMU's `-cpu max` (card C8): QEMU's
/// `cortex-a53` with the 16K granule and 48 bits of physical address. It
/// is no CPU of a machine: the streams of that test stay inside what an
/// Armv8.0 walk and the walk of `max` agree on.
pub static QEMU_MAX_WALK: CpuModel = CpuModel {
    name: "qemu-max-walk",
    resets: &[
        ("MIDR_EL1", 0x410f_d034),
        ("ID_AA64PFR0_EL1", 0x22),
        // PARange 48 bits, 16 bits of ASID, and the 4K, 16K and 64K
        // granules.
        ("ID_AA64MMFR0_EL1", 0x0010_1125),
    ],
    ccsidr: CCSIDR,
    features: Features::SET_3D,
    extensions: Extensions::NONE,
    pac: None,
};

#[cfg(test)]
mod tests;
