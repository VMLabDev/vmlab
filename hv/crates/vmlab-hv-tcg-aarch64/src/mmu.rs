//! Address translation (card C8, DESIGN.md R12, A4): the stage-1 walk of the
//! EL1&0 regime with its parameters as data, the permissions, the faults with
//! their status codes, and the softmmu TLB of one CPU.
//!
//! The first half of the file is pure: `walk` takes the control registers as
//! a value and reads descriptors through a function. The granule (4K, 16K or
//! 64K), the size of each half of the address space and the size of a
//! physical address are numbers in `Controls`, so nothing is written for one
//! granule (A4). A regime is a value too (G4): EL1&0 is the one that exists.
//!
//! The second half, `Mmu`, puts the generic TLB of `vmlab-hv-tcg` in front of
//! the walk. An entry is one 4K page of a mapping, tagged with its ASID
//! unless the mapping is global. A fault is never kept.
//!
//! With the JIT on, the `Mmu` also keeps the fast TLB of compiled code (3e
//! DESIGN.md H7), whose entries are copies of its own with their host
//! address. Every flush of its own entries flushes the fast TLB too
//! (H7b), and so does every change of the controls, also one of the table
//! base or of the ASID alone, because a fast entry has no ASID.
//!
//! The CPU of phase 3d is Armv8.0: no hardware update of the access flag and
//! no dirty state. A descriptor with the access flag clear takes an access
//! flag fault, and the guest sets the flag. QEMU's `cortex-a53` does the
//! same.
//!
//! Sources read (DESIGN.md "Sources"):
//! - S6: the lockstep against QEMU with the MMU on (`VERIFICATION.md`, card
//!   C8): ESR_EL1, FAR_EL1 and PAR_EL1 are compared after every instruction,
//!   for random translation tables. Where this file says "QEMU", the
//!   behaviour was seen there.
//! - The layout of a translation table descriptor, of TCR_EL1 and of the
//!   fault status codes is general knowledge of the architecture's public
//!   register and descriptor formats. No file of S2 to S5 was opened, and no
//!   text of the Arm manual. QEMU's source was not read (X1), and no Arm
//!   pseudocode (X2).

use crate::state::State;
use crate::sysreg::{self, reg};
use vmlab_hv_tcg::tlb::{Entry, PAGE_BITS, Tlb};
use vmlab_hv_tcg::{Error, Memory};
use vmlab_hv_tcg_jit::tlb::FastTlb;

#[cfg(test)]
mod pages_tests;

/// A translation regime (DESIGN.md G4). EL2&0 comes with a CPU that has
/// EL2 (E6 of phase asahi), whose HCR_EL2.E2H is always set: no CPU here
/// has the regime of EL2 alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Regime {
    /// EL1 and EL0, through TTBR0_EL1 and TTBR1_EL1.
    El10,
    /// EL2 and EL0 while HCR_EL2.TGE is set, through TTBR0_EL2 and
    /// TTBR1_EL2, with an ASID as EL1&0 has.
    El20,
}

/// TCR.AS: the ASIDs have 16 bits and not eight.
const TCR_AS: u64 = 1 << 36;

/// The regimes that a CPU keeps a TLB for.
pub const REGIMES: usize = 2;

impl Regime {
    pub fn index(self) -> usize {
        match self {
            Self::El10 => 0,
            Self::El20 => 1,
        }
    }

    /// The regime that the current level of `state` runs in.
    #[inline]
    pub fn of(state: &State) -> Self {
        if state.host() { Self::El20 } else { Self::El10 }
    }

    /// The SCTLR, TCR, TTBR0, TTBR1 and MAIR of the regime, as rows.
    pub fn rows(self) -> [usize; 5] {
        match self {
            Self::El10 => [
                reg::SCTLR_EL1,
                reg::TCR_EL1,
                reg::TTBR0_EL1,
                reg::TTBR1_EL1,
                reg::MAIR_EL1,
            ],
            Self::El20 => [
                reg::SCTLR_EL2,
                reg::TCR_EL2,
                reg::TTBR0_EL2,
                reg::TTBR1_EL2,
                reg::MAIR_EL2,
            ],
        }
    }
}

/// What an access does with its memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Read,
    Write,
    Execute,
}

/// The permissions of a page, and its memory type, as the bits of
/// `Translation::flags` and of a TLB entry.
pub mod flag {
    /// EL1 may read, write, execute.
    pub const PR: u8 = 1;
    pub const PW: u8 = 2;
    pub const PX: u8 = 4;
    /// EL0 may read, write, execute.
    pub const UR: u8 = 8;
    pub const UW: u8 = 16;
    pub const UX: u8 = 32;
    /// Device memory: an access that is not aligned to its size faults.
    pub const DEVICE: u8 = 64;
    /// EL0 may read the page by its descriptors, and E0PD takes that away
    /// (N15): PAN still takes a privileged access to it (N1). Only an entry
    /// of the TLB has it (`Mmu::page`).
    pub const E0PD_USER: u8 = 128;
}

/// The bit of `flags` that an access of `kind` needs. `user`: the access is
/// made as EL0.
#[inline(always)]
pub fn needed(kind: Kind, user: bool) -> u8 {
    let bit = match kind {
        Kind::Read => flag::PR,
        Kind::Write => flag::PW,
        Kind::Execute => flag::PX,
    };
    if user { bit << 3 } else { bit }
}

/// The bit of a need (`Mmu::need`) that says that PSTATE.PAN is set and the
/// access is a privileged data access (N1 of phase-aarch64-v8x): it is not
/// made to a page that EL0 can read. No bit of `flag` has it.
pub const PAN: u8 = 128;

/// Whether a page of `flags` lets an access of `need` through: `flags` has
/// a bit of `need`, and with `PAN` in `need` the page is not one that EL0
/// can read by its descriptors (`flag::UR`, or `flag::E0PD_USER` where E0PD
/// took that away). The test has no branch.
#[inline(always)]
pub fn allows(flags: u8, need: u8) -> bool {
    let pan = 0u8.wrapping_sub(need >> 7) & (flag::UR | flag::E0PD_USER);
    flags & need & !PAN != 0 && flags & pan == 0
}

const _: () = assert!(PAN == 128 && flag::DEVICE < PAN);

/// Why a translation or an access fails.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FaultKind {
    /// An address is wider than the output size.
    AddressSize,
    /// No valid descriptor.
    Translation,
    /// The access flag of the descriptor is clear.
    AccessFlag,
    Permission,
    /// The memory holds nothing where a descriptor is.
    ExternalOnWalk,
    /// The memory holds nothing at the translated address.
    External,
    /// An address that is not a multiple of the size of the access, where
    /// the access asks for that.
    Alignment,
}

/// A fault with the level of the walk that found it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fault {
    pub kind: FaultKind,
    pub level: u8,
    /// A fault of stage 2 (E9 of phase asahi): EL2 takes it, with the
    /// IPA in HPFAR_EL2. `None`: a fault of stage 1.
    pub stage2: Option<Stage2Fault>,
}

/// What a fault of stage 2 says beside its kind and level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stage2Fault {
    /// The intermediate physical address that stage 2 did not translate.
    pub ipa: u64,
    /// The fault came from a read of a descriptor of stage 1 (S1PTW).
    pub s1ptw: bool,
    /// For a fault at the output address of stage 1: the flags and the
    /// level that stage 1 gave the address. A permission fault of stage 1
    /// comes before the fault of stage 2 (`Mmu::translate`).
    pub s1_flags: u8,
    pub s1_level: u8,
}

impl Fault {
    pub const EXTERNAL: Self = Self::new(FaultKind::External, 0);
    pub const ALIGNMENT: Self = Self::new(FaultKind::Alignment, 0);

    /// A fault of stage 1.
    pub const fn new(kind: FaultKind, level: u8) -> Self {
        Self {
            kind,
            level,
            stage2: None,
        }
    }

    /// The fault as one of stage 2 at `ipa`.
    pub fn in_stage2(self, ipa: u64, s1ptw: bool, s1_flags: u8, s1_level: u8) -> Self {
        Self {
            stage2: Some(Stage2Fault {
                ipa,
                s1ptw,
                s1_flags,
                s1_level,
            }),
            ..self
        }
    }

    /// The fault status code of ESR_EL1 and PAR_EL1.
    pub fn status(self) -> u8 {
        let level = self.level & 3;
        match self.kind {
            FaultKind::AddressSize => level,
            FaultKind::Translation => 0x04 | level,
            FaultKind::AccessFlag => 0x08 | level,
            FaultKind::Permission => 0x0c | level,
            FaultKind::External => 0x10,
            FaultKind::ExternalOnWalk => 0x14 | level,
            FaultKind::Alignment => 0x21,
        }
    }
}

/// The control registers of a regime as the walk reads them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Controls {
    /// SCTLR.M: stage 1 is on.
    pub enabled: bool,
    /// SCTLR.WXN: what can be written cannot be executed.
    pub wxn: bool,
    /// SCTLR.A: every access that is not aligned to its size faults.
    pub strict_alignment: bool,
    pub tcr: u64,
    pub ttbr: [u64; 2],
    pub mair: u64,
    /// The width of a physical address of the CPU.
    pub pa_bits: u32,
    /// The granules that the CPU has, by their shift: bit 12, 14 and 16.
    pub granules: u32,
    /// The CPU has E0PD (N15): TCR.E0PD0 and E0PD1 act.
    pub e0pd: bool,
    /// The CPU has BTI (N16): the bit 50 of a block or page descriptor is
    /// GP, the page is guarded.
    pub bti: bool,
    /// The permission registers of SPRR while it is on, on a model with it
    /// (phase asahi N21, card Z18): the rights of a leaf come from them
    /// and not from the fixed function, and WXN does not act.
    pub sprr: Option<crate::gxf::Sprr>,
    /// Stage 2 of the regime EL1&0 while HCR_EL2.VM is set (E9 of phase
    /// asahi). `None` for EL2&0 and on a model without EL2.
    pub stage2: Option<Stage2>,
}

/// The controls of stage 2 (E9 of phase asahi): VTCR_EL2, VTTBR_EL2 and
/// HCR_EL2.PTW.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stage2 {
    pub vtcr: u64,
    pub vttbr: u64,
    /// HCR_EL2.PTW: a descriptor of stage 1 in Device memory of stage 2 is
    /// a permission fault of stage 2.
    pub ptw: bool,
}

impl Stage2 {
    /// Stage 2 of the regime EL1&0 in `state`: on a model with EL2, while
    /// HCR_EL2.VM is set.
    #[inline]
    pub fn of(state: &State) -> Option<Self> {
        let regs = &state.system.regs;
        let hcr = regs[reg::HCR_EL2];
        (hcr & sysreg::HCR_VM != 0 && state.has_el2()).then(|| Self {
            vtcr: regs[reg::VTCR_EL2],
            vttbr: regs[reg::VTTBR_EL2],
            ptw: hcr & sysreg::HCR_PTW != 0,
        })
    }

    /// The VMID of VTTBR_EL2: eight bits, which the CPUs here have.
    pub fn vmid(&self) -> u16 {
        (self.vttbr >> 48) as u16 & 0xff
    }
}

impl Controls {
    /// The controls of `regime` in `state`. With E2H set the registers of
    /// EL2&0 have the layout of those of EL1&0 (E6 of phase asahi).
    pub fn of(state: &State, regime: Regime) -> Self {
        let [sctlr, tcr, ttbr0, ttbr1, mair] = regime.rows();
        let regs = &state.system.regs;
        let features = regs[sysreg::index("ID_AA64MMFR0_EL1")];
        let mut granules = 0;
        // TGran4 and TGran64: 0 says that the CPU has the granule. TGran16:
        // 1 says so.
        if (features >> 28) & 15 == 0 {
            granules |= 1 << 12;
        }
        if (features >> 20) & 15 == 1 {
            granules |= 1 << 14;
        }
        if (features >> 24) & 15 == 0 {
            granules |= 1 << 16;
        }
        let sctlr = regs[sctlr];
        // TCR.AS is RES0 on a CPU whose ASIDs have eight bits (ASIDBits 0).
        let mut tcr = regs[tcr];
        if (features >> 4) & 15 == 0 {
            tcr &= !TCR_AS;
        }
        Self {
            enabled: sctlr & sysreg::sctlr::M != 0,
            wxn: sctlr & sysreg::sctlr::WXN != 0,
            strict_alignment: sctlr & sysreg::sctlr::A != 0,
            tcr,
            ttbr: [regs[ttbr0], regs[ttbr1]],
            mair: regs[mair],
            pa_bits: state.physical_address_bits(),
            granules,
            e0pd: state
                .system
                .model
                .extensions
                .contains(sysreg::Extensions::E0PD),
            bti: state
                .system
                .model
                .extensions
                .contains(sysreg::Extensions::BTI),
            sprr: crate::gxf::sprr(state, regime == Regime::El20),
            stage2: if regime == Regime::El10 {
                Stage2::of(state)
            } else {
                None
            },
        }
    }

    /// The regime's privileged level runs guarded (GXF), with SPRR on.
    pub fn guarded(&self) -> bool {
        self.sprr.is_some_and(|sprr| sprr.guarded)
    }

    /// Whether an access of EL0 to `va`, which is untagged already, takes a
    /// translation fault at level 0 before any walk (E0PD, N15): the MMU is
    /// on and TCR.E0PD of the half of `va` is set (the bits 55 and 56).
    pub fn e0pd_faults(&self, va: u64) -> bool {
        let upper = va & (1 << 55) != 0;
        self.e0pd && self.enabled && self.tcr & (1 << (55 + u32::from(upper))) != 0
    }

    /// TCR.TBI0 and TBI1 as the bits 0 and 1.
    pub fn tbi(&self) -> u8 {
        (self.tcr >> 37) as u8 & 3
    }

    /// The ASID that the non-global entries of now belong to: of TTBR1 when
    /// TCR.A1 is set, else of TTBR0, and eight bits unless TCR.AS is set.
    pub fn asid(&self) -> u16 {
        let ttbr = self.ttbr[usize::from(self.tcr & (1 << 22) != 0)];
        let asid = (ttbr >> 48) as u16;
        if self.tcr & TCR_AS != 0 {
            asid
        } else {
            asid & 0xff
        }
    }

    /// The width of an output address: TCR.IPS, and at most what the CPU
    /// has.
    pub fn output_bits(&self) -> u32 {
        let ips = [32, 36, 40, 42, 44, 48, 52]
            .get(((self.tcr >> 32) & 7) as usize)
            .copied()
            .unwrap_or(52);
        ips.min(self.pa_bits)
    }

    /// TBI0 and TBI1 as they hold for an instruction address: without the
    /// halves that TCR.TBID0 and TBID1 (the bits 51 and 52) take out. Those
    /// two bits belong to pointer authentication, which this CPU does not
    /// have, and QEMU's `cortex-a53` acts on them all the same: the lockstep
    /// found a branch that kept its tag. We follow QEMU (DESIGN.md P2, U1).
    pub fn tbi_of_instructions(&self) -> u8 {
        tbi_of_instructions(self.tcr)
    }

    /// `va` without the bits that the regime ignores: with TCR.TBI of its
    /// half set, the top byte is the bit 55 repeated. `execute`: `va` is an
    /// instruction address.
    pub fn untagged(&self, va: u64, execute: bool) -> u64 {
        let upper = va & (1 << 55) != 0;
        let tbi = if execute {
            self.tbi_of_instructions()
        } else {
            self.tbi()
        };
        if tbi & (1 << u8::from(upper)) == 0 {
            va
        } else if upper {
            va | 0xff << 56
        } else {
            va & !(0xff << 56)
        }
    }

    /// The parameters of the half of the address space that `va` is in.
    fn half(&self, va: u64) -> Half {
        let upper = va & (1 << 55) != 0;
        let fields = if upper { self.tcr >> 16 } else { self.tcr };
        let granule = match ((fields >> 14) & 3, upper) {
            (0, false) | (2, true) => 12,
            (2, false) | (1, true) => 14,
            (1, false) | (3, true) => 16,
            // TG0 3 and TG1 0 are reserved.
            _ => 12,
        };
        Half {
            upper,
            tsz: (fields & 0x3f) as u32,
            granule: self.supported(granule),
            disabled: fields & (1 << 7) != 0,
            // TCR.HPD0 and HPD1, the bits 41 and 42, belong to Armv8.1, and
            // QEMU's `cortex-a53` acts on them all the same (the lockstep
            // of card C8). We follow QEMU (DESIGN.md P2, U1).
            flat: self.tcr & (1 << (41 + u32::from(upper))) != 0,
            table: self.ttbr[usize::from(upper)],
        }
    }

    /// The granule that the walk uses for one that TCR selects. A granule
    /// that the CPU does not have is replaced by one that it has.
    fn supported(&self, granule: u32) -> u32 {
        if self.granules & (1 << granule) != 0 {
            return granule;
        }
        [12, 16, 14]
            .into_iter()
            .find(|other| self.granules & (1 << other) != 0)
            .unwrap_or(12)
    }
}

/// TBI0 and TBI1 of a TCR as they hold for an instruction address.
pub fn tbi_of_instructions(tcr: u64) -> u8 {
    (tcr >> 37) as u8 & 3 & !((tcr >> 51) as u8 & 3)
}

struct Half {
    upper: bool,
    tsz: u32,
    /// The shift of the granule: 12, 14 or 16.
    granule: u32,
    /// TCR.EPD: no walk through this half.
    disabled: bool,
    /// TCR.HPD: a table descriptor takes no permission away.
    flat: bool,
    table: u64,
}

/// What an address translates to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Translation {
    /// The physical address of the 4K page that holds the address.
    pub page: u64,
    /// `flag` bits.
    pub flags: u8,
    /// Log2 of the size of the mapping: of the page or the block.
    pub span: u8,
    /// The level of the descriptor, for a permission fault.
    pub level: u8,
    /// Not tagged with an ASID.
    pub global: bool,
    /// The byte of MAIR that the descriptor selects.
    pub attributes: u8,
    /// The shareability field of the descriptor.
    pub shareability: u8,
    /// The GP bit of the descriptor on a CPU with BTI (N16): the first
    /// instruction after an indirect branch is checked here.
    pub guarded: bool,
    /// The index of SPRR of the leaf (`gxf::index`): the field of the
    /// permission registers that gives its rights.
    pub index: u8,
}

/// The bit of the flags of a TLB entry, above the level, that says that
/// the page is guarded (`Translation::guarded`).
pub const GUARDED_ENTRY: u16 = 1 << 15;
/// The place of `Translation::index` in the flags of a TLB entry.
const INDEX_SHIFT: u32 = 10;

/// `Translation::index` from the flags of a TLB entry: the class of the page
/// in the fast TLB (`Mmu::rights_changed`).
pub fn entry_index(flags: u16) -> u8 {
    (flags >> INDEX_SHIFT) as u8 & 15
}

const fn fault(kind: FaultKind, level: u8) -> Fault {
    Fault::new(kind, level)
}

/// The bits 47 to 12 of a descriptor or of a table base.
const ADDRESS: u64 = 0x0000_ffff_ffff_f000;

/// The shape of a walk for a granule of `1 << granule` bytes and an input
/// address of `input` bits: the first level, the count of address bits that
/// the first level resolves, and the count that every later level resolves.
/// A table holds 8-byte descriptors, so a level resolves `granule - 3` bits,
/// and the table of the first level holds as many entries as the input size
/// leaves for it.
pub fn geometry(granule: u32, input: u32) -> (u32, u32, u32) {
    let stride = granule - 3;
    let levels = (input - granule).div_ceil(stride);
    (4 - levels, input - granule - stride * (levels - 1), stride)
}

/// Translate `va`, which is untagged already, through stage 1. `read` gives
/// the eight bytes of a descriptor at a physical address, or `None` where
/// the memory holds nothing. The permissions of the result are not checked
/// against an access.
pub fn walk(
    controls: &Controls,
    va: u64,
    read: &mut dyn FnMut(u64) -> Option<u64>,
) -> Result<Translation, Fault> {
    walk_stage1(controls, va, &mut |address, level| {
        read(address).ok_or(fault(FaultKind::ExternalOnWalk, level))
    })
}

/// The walk of stage 1. `read` gives the descriptor at an address of the
/// output of stage 1 for a walk at `level`, or the fault of that read: an
/// external abort, or a fault of stage 2 for a descriptor that stage 2
/// does not translate (E9 of phase asahi).
fn walk_stage1(
    controls: &Controls,
    va: u64,
    read: &mut dyn FnMut(u64, u8) -> Result<u64, Fault>,
) -> Result<Translation, Fault> {
    if !controls.enabled {
        // Stage 1 is off: the address is the physical address, everything is
        // allowed, and data is Device memory. That is why QEMU faults every
        // access that is not aligned while the MMU is off (card C3).
        if va >> controls.pa_bits != 0 {
            return Err(fault(FaultKind::AddressSize, 0));
        }
        return Ok(Translation {
            page: va & !0xfff,
            flags: 0x3f | flag::DEVICE,
            span: PAGE_BITS as u8,
            level: 0,
            global: true,
            attributes: 0,
            shareability: 0,
            // With stage 1 off no page is guarded.
            guarded: false,
            index: 0,
        });
    }
    let half = controls.half(va);
    // A size of a half outside 16 to 39 names no address space of Armv8.0:
    // QEMU translates nothing through such a half.
    if !(16..=39).contains(&half.tsz) {
        return Err(fault(FaultKind::Translation, 0));
    }
    let input = 64 - half.tsz;
    // Every bit above the input size is the bit that selects the half.
    let above = va >> input;
    let expected = if half.upper { u64::MAX >> input } else { 0 };
    if above != expected || half.disabled {
        return Err(fault(FaultKind::Translation, 0));
    }
    let granule = half.granule;
    let (start, first_bits, stride) = geometry(granule, input);
    let output = controls.output_bits();
    // The bits of TTBR below the size of the first table are not address
    // bits. A first table that is smaller than 4K has address bits below
    // bit 12.
    let mut table = half.table & 0x0000_ffff_ffff_ffff & !((8u64 << first_bits) - 1);
    if table >> output != 0 {
        return Err(fault(FaultKind::AddressSize, 0));
    }
    // What the table descriptors on the way take away: no access from EL0,
    // no write, no execution at EL0, no execution at EL1.
    let (mut no_user, mut read_only, mut uxn, mut pxn) = (false, false, false, false);
    for level in start..=3 {
        let shift = granule + stride * (3 - level);
        let bits = if level == start { first_bits } else { stride };
        let index = (va >> shift) & ((1 << bits) - 1);
        let level = level as u8;
        let descriptor = read(table | index << 3, level)?;
        if descriptor & 1 == 0 {
            return Err(fault(FaultKind::Translation, level));
        }
        let is_table = descriptor & 2 != 0;
        if level < 3 && is_table {
            if !half.flat {
                no_user |= descriptor & (1 << 61) != 0;
                read_only |= descriptor & (1 << 62) != 0;
                uxn |= descriptor & (1 << 60) != 0;
                pxn |= descriptor & (1 << 59) != 0;
            }
            table = descriptor & ADDRESS & !((1u64 << granule) - 1);
            if table >> output != 0 {
                return Err(fault(FaultKind::AddressSize, level));
            }
            continue;
        }
        // A block exists at the levels 1 and 2 of the 4K granule and at the
        // level 2 of the others. At level 3 the bit 1 says "page".
        let block_level = level == 2 || (level == 1 && granule == 12);
        if (level == 3 && !is_table) || (level < 3 && !block_level) {
            return Err(fault(FaultKind::Translation, level));
        }
        let base = descriptor & ADDRESS & !((1u64 << shift) - 1);
        if base >> output != 0 {
            return Err(fault(FaultKind::AddressSize, level));
        }
        if descriptor & (1 << 10) == 0 {
            return Err(fault(FaultKind::AccessFlag, level));
        }
        // AP[2:1] of the descriptor: bit 6 opens EL0, bit 7 takes writes
        // away.
        let leaf = crate::gxf::index(
            descriptor & (1 << 7) != 0,
            descriptor & (1 << 6) != 0,
            descriptor & (1 << 54) != 0,
            descriptor & (1 << 53) != 0,
        );
        let user = descriptor & (1 << 6) != 0 && !no_user;
        let writable = descriptor & (1 << 7) == 0 && !read_only;
        uxn |= descriptor & (1 << 54) != 0;
        pxn |= descriptor & (1 << 53) != 0;
        let user_write = user && writable;
        let attributes = (controls.mair >> (8 * ((descriptor >> 2) & 7))) as u8;
        let device = if attributes & 0xf0 == 0 {
            flag::DEVICE
        } else {
            0
        };
        let translation = |flags: u8| {
            let within = va & ((1u64 << shift) - 1);
            Ok(Translation {
                page: (base | within) & !0xfff,
                flags: flags | device,
                span: shift as u8,
                level,
                global: descriptor & (1 << 11) == 0,
                attributes,
                shareability: (descriptor >> 8) as u8 & 3,
                guarded: controls.bti && descriptor & (1 << 50) != 0,
                index: leaf as u8,
            })
        };
        // SPRR (N21): the four bits of the leaf are an index into the
        // permission registers of the regime. What the tables took away
        // does not change it (card #3688, `gxf`, "The tables").
        if let Some(sprr) = &controls.sprr {
            return translation(sprr.flags(leaf));
        }
        let mut flags = flag::PR;
        if writable {
            flags |= flag::PW;
        }
        if user {
            flags |= flag::UR;
        }
        if user_write {
            flags |= flag::UW;
        }
        // What EL0 can write, EL1 does not execute. With WXN, what a level
        // can write it does not execute.
        if !pxn && !user_write && !(controls.wxn && writable) {
            flags |= flag::PX;
        }
        if !uxn && !(controls.wxn && user_write) {
            flags |= flag::UX;
        }
        return translation(flags);
    }
    // The loop returns at level 3 at the latest.
    Err(fault(FaultKind::Translation, 3))
}

/// What stage 2 gives an intermediate physical address (E9 of phase asahi).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stage2Page {
    /// The physical address of the 4K page that holds the address.
    pub page: u64,
    /// `flag` bits: S2AP gives the reads and the writes of EL1 and EL0
    /// alike, XN their execution, and MemAttr Device memory.
    pub flags: u8,
    pub level: u8,
    /// Log2 of the size of the mapping.
    pub span: u8,
    /// MemAttr, the bits 5 to 2 of the descriptor.
    pub memattr: u8,
    pub shareability: u8,
}

/// The walk of stage 2 for `ipa`, under VTCR_EL2 and VTTBR_EL2. `pa_bits`
/// and `granules` are those of the CPU (`Controls`). The faults have no
/// stage 2 mark: the caller gives them theirs.
///
/// VTCR_EL2: T0SZ (the input size), SL0 (the first level: 2, 1 or 0 for
/// the 4K granule, 3, 2 or 1 for the others), TG0 and PS (the output
/// size). The first level may resolve up to four bits more than a table
/// holds: up to 16 tables side by side, aligned to their whole size.
pub fn walk_stage2(
    stage2: &Stage2,
    pa_bits: u32,
    granules: u32,
    ipa: u64,
    read: &mut dyn FnMut(u64) -> Option<u64>,
) -> Result<Stage2Page, Fault> {
    let vtcr = stage2.vtcr;
    let tsz = (vtcr & 0x3f) as u32;
    let wanted = match (vtcr >> 14) & 3 {
        0 => 12,
        1 => 16,
        2 => 14,
        _ => 12,
    };
    let granule = if granules & (1 << wanted) != 0 {
        wanted
    } else {
        [12, 16, 14]
            .into_iter()
            .find(|other| granules & (1 << other) != 0)
            .unwrap_or(12)
    };
    let output = [32, 36, 40, 42, 44, 48, 52]
        .get(((vtcr >> 16) & 7) as usize)
        .copied()
        .unwrap_or(52)
        .min(pa_bits);
    if !(16..=39).contains(&tsz) {
        return Err(fault(FaultKind::Translation, 0));
    }
    let input = 64 - tsz;
    let sl0 = ((vtcr >> 6) & 3) as u32;
    let start = match (granule, sl0) {
        (12, 0..=2) => 2 - sl0,
        (14 | 16, 0..=2) => 3 - sl0,
        _ => return Err(fault(FaultKind::Translation, 0)),
    };
    let stride = granule - 3;
    let below = granule + stride * (3 - start);
    // The first level resolves what the input size leaves it: at least one
    // bit, and at most four more than one table holds. An input wider than
    // the physical addresses of the CPU is not a configuration of stage 2.
    if input <= below || input - below > stride + 4 || input > pa_bits {
        return Err(fault(FaultKind::Translation, 0));
    }
    let first_bits = input - below;
    if ipa >> input != 0 {
        return Err(fault(FaultKind::Translation, 0));
    }
    let mut table = stage2.vttbr & 0x0000_ffff_ffff_fffe & !((8u64 << first_bits) - 1);
    if table >> output != 0 {
        return Err(fault(FaultKind::AddressSize, 0));
    }
    for level in start..=3 {
        let shift = granule + stride * (3 - level);
        let bits = if level == start { first_bits } else { stride };
        let index = (ipa >> shift) & ((1 << bits) - 1);
        let level = level as u8;
        let Some(descriptor) = read(table | index << 3) else {
            return Err(fault(FaultKind::ExternalOnWalk, level));
        };
        if descriptor & 1 == 0 {
            return Err(fault(FaultKind::Translation, level));
        }
        let is_table = descriptor & 2 != 0;
        if level < 3 && is_table {
            table = descriptor & ADDRESS & !((1u64 << granule) - 1);
            if table >> output != 0 {
                return Err(fault(FaultKind::AddressSize, level));
            }
            continue;
        }
        let block_level = level == 2 || (level == 1 && granule == 12);
        if (level == 3 && !is_table) || (level < 3 && !block_level) {
            return Err(fault(FaultKind::Translation, level));
        }
        let base = descriptor & ADDRESS & !((1u64 << shift) - 1);
        if base >> output != 0 {
            return Err(fault(FaultKind::AddressSize, level));
        }
        if descriptor & (1 << 10) == 0 {
            return Err(fault(FaultKind::AccessFlag, level));
        }
        let memattr = (descriptor >> 2) as u8 & 15;
        let mut flags = 0;
        // S2AP: bit 6 lets EL1 and EL0 read, bit 7 write. XN, the bit 54,
        // takes the execution of both away: the CPUs here have no XNX.
        if descriptor & (1 << 6) != 0 {
            flags |= flag::PR | flag::UR;
        }
        if descriptor & (1 << 7) != 0 {
            flags |= flag::PW | flag::UW;
        }
        if descriptor & (1 << 54) == 0 {
            flags |= flag::PX | flag::UX;
        }
        if memattr & 0b1100 == 0 {
            flags |= flag::DEVICE;
        }
        let within = ipa & ((1u64 << shift) - 1);
        return Ok(Stage2Page {
            page: (base | within) & !0xfff,
            flags,
            level,
            span: shift as u8,
            memattr,
            shareability: (descriptor >> 8) as u8 & 3,
        });
    }
    Err(fault(FaultKind::Translation, 3))
}

/// The flags of an address that stage 1 gave `s1` and stage 2 `s2`: a
/// right that both give, and Device memory where either says so. A page
/// that EL0 can read by stage 1 stays one for PAN (`flag::E0PD_USER`)
/// where stage 2 takes the read away.
pub fn combine_flags(s1: u8, s2: u8) -> u8 {
    let rights = flag::PR | flag::PW | flag::PX | flag::UR | flag::UW | flag::UX;
    let mut flags = s1 & s2 & rights | (s1 | s2) & flag::DEVICE | s1 & flag::E0PD_USER;
    if s1 & flag::UR != 0 && flags & flag::UR == 0 {
        flags |= flag::E0PD_USER;
    }
    flags
}

/// The memory attributes, as a byte of MAIR, of an address with the
/// attributes `s1` of stage 1 and the MemAttr `s2` of stage 2: the
/// stronger of the two. Device memory of either stage is Device memory,
/// the stronger of two Device types (nGnRnE before nGnRE before nGRE
/// before GRE). Of two Normal types, for the inner and the outer half:
/// Non-cacheable before Write-Through before Write-Back.
pub fn combine_attributes(s1: u8, s2: u8) -> u8 {
    let s1_device = s1 & 0xf0 == 0;
    let s2_device = s2 & 0b1100 == 0;
    match (s1_device, s2_device) {
        (true, true) => (s1 & 0x0c).min((s2 & 3) << 2),
        (true, false) => s1,
        (false, true) => (s2 & 3) << 2,
        (false, false) => {
            // A half of stage 2: 1 Non-cacheable, 2 Write-Through, 3
            // Write-Back. A half of MAIR: 0b0100 Non-cacheable, 0b00RW
            // and 0b10RW Write-Through, 0b01RW and 0b11RW Write-Back.
            let half = |mair: u8, s2: u8| -> u8 {
                let kind = if mair == 0b0100 {
                    1
                } else if mair & 0b0100 == 0 {
                    2
                } else {
                    3
                };
                match kind.min(s2) {
                    1 => 0b0100,
                    2 if kind == 3 => 0b1000 | mair & 3,
                    _ => mair,
                }
            };
            half(s1 >> 4, s2 >> 2) << 4 | half(s1 & 15, s2 & 3)
        }
    }
}

/// The shareability of an address with `s1` of stage 1 and `s2` of stage
/// 2: the wider of the two (outer, 2, before inner, 3, before none, 0).
pub fn combine_shareability(s1: u8, s2: u8) -> u8 {
    let rank = |sh: u8| match sh {
        2 => 2,
        3 => 1,
        _ => 0,
    };
    if rank(s1) >= rank(s2) { s1 } else { s2 }
}

/// Translate `va`, which is untagged already, through stage 1 and, where
/// `controls` has it, stage 2 (E9 of phase asahi). With `output` false
/// the result is the address that stage 1 gives, an IPA: the walk of
/// stage 1 still reads its descriptors through stage 2 (`AT S1E1R`).
///
/// A fault of stage 2 at a descriptor of stage 1 says S1PTW. One at the
/// output of stage 1 keeps the flags and the level of stage 1, so that
/// a permission fault of stage 1 comes first (`Mmu::translate`).
pub fn walk_stages(
    controls: &Controls,
    va: u64,
    output: bool,
    read: &mut dyn FnMut(u64) -> Option<u64>,
) -> Result<Translation, Fault> {
    let Some(stage2) = controls.stage2 else {
        return walk(controls, va, read);
    };
    let s1 = {
        let mut through = |ipa: u64, level: u8| -> Result<u64, Fault> {
            let page = walk_stage2(&stage2, controls.pa_bits, controls.granules, ipa, read)
                .map_err(|fault| fault.in_stage2(ipa, true, 0, 0))?;
            // The walk reads its descriptors.
            if page.flags & flag::PR == 0 {
                return Err(fault(FaultKind::Permission, page.level).in_stage2(ipa, true, 0, 0));
            }
            // HCR_EL2.PTW takes Device memory of stage 2 away from it: a
            // permission fault of level 0, as QEMU's `max` reports it, not
            // the level of either walk (the lockstep `el2-s2` of card Z20).
            if stage2.ptw && page.flags & flag::DEVICE != 0 {
                return Err(fault(FaultKind::Permission, 0).in_stage2(ipa, true, 0, 0));
            }
            read(page.page | (ipa & 0xfff)).ok_or(fault(FaultKind::ExternalOnWalk, level))
        };
        walk_stage1(controls, va, &mut through)?
    };
    if !output {
        return Ok(s1);
    }
    let ipa = s1.page | (va & 0xfff);
    let s2 = walk_stage2(&stage2, controls.pa_bits, controls.granules, ipa, read)
        .map_err(|fault| fault.in_stage2(ipa, false, s1.flags, s1.level))?;
    // With stage 1 off its attributes are Device-nGnRnE, which no stage 2
    // attribute makes weaker.
    Ok(Translation {
        page: s2.page,
        flags: combine_flags(s1.flags, s2.flags),
        span: s1.span,
        level: s1.level,
        global: s1.global,
        attributes: combine_attributes(s1.attributes, s2.memattr),
        shareability: combine_shareability(s1.shareability, s2.shareability),
        guarded: s1.guarded,
        index: s1.index,
    })
}

/// PAR_EL1 after an address translation instruction that succeeded.
pub fn par_of(translation: &Translation) -> u64 {
    // QEMU reports Device memory and memory that is not cached as outer
    // shareable. The byte 0x40 is no memory type of Armv8.0, and QEMU
    // takes it as not cached too.
    let attributes = translation.attributes;
    let shareability = if attributes & 0xf0 == 0 || attributes == 0x44 || attributes == 0x40 {
        2
    } else {
        u64::from(translation.shareability)
    };
    // Bit 11 reads as one, and bit 9 says "not secure": this CPU has no
    // secure state, and QEMU sets it.
    // PA[51:48] above PA[47:12] for a CPU of 52 bits (`vmlab-v8.5-el2`
    // with the MMU off); the walk of a CPU of fewer bits gives none.
    (translation.page & 0x000f_ffff_ffff_f000)
        | 1 << 11
        | 1 << 9
        | shareability << 7
        | u64::from(attributes) << 56
}

/// PAR_EL1 after an address translation instruction that failed. A fault
/// of stage 2 sets S (bit 9), and PTW (bit 8) where it came from a
/// descriptor of stage 1 (E9 of phase asahi).
pub fn par_fault(fault: Fault) -> u64 {
    let stage2 = match fault.stage2 {
        Some(stage2) => 1 << 9 | u64::from(stage2.s1ptw) << 8,
        None => 0,
    };
    1 | u64::from(fault.status() & 0x3f) << 1 | stage2 | 1 << 11
}

/// Whether the top byte of `va` is its bit 55 repeated.
#[inline(always)]
pub fn canonical(va: u64) -> bool {
    ((va as i64) << 8 >> 8) as u64 == va
}

/// Why `Mmu::translate` gives no address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Miss {
    Fault(Fault),
    /// An error of the host, not of the guest.
    Host(String),
}

impl From<Fault> for Miss {
    fn from(fault: Fault) -> Self {
        Self::Fault(fault)
    }
}

/// Log2 of the entries of the TLB of a regime. 2,048 entries of 40 bytes
/// are 80 KiB, which a host core keeps in its L2 cache.
const TLB_BITS: u32 = 11;

/// The bits of a page number that an invalidation by address names: the
/// address bits 55 to 12.
const TLBI_PAGE_BITS: u64 = (1 << 44) - 1;

/// The pages of 4K up to which a `TLBI` by range drops page by page
/// (`Mmu::flush_range`), and past which it drops every entry of the TLB. 512 is one
/// block of 2 MiB of the 4K granule.
const RANGE_PAGES: u64 = 512;

/// What an invalidation takes from the jump cache of the JIT, which holds
/// translations of instruction fetches beside the TLB (card #2990). It names
/// at least what the TLB drops.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JumpDrop {
    /// The entries fetched through a mapping that holds one of the `count`
    /// pages of 4K from the page number `page`, of every ASID.
    Pages { page: u64, count: u64 },
    /// The entries of one ASID, of both guarded states. The global ones of
    /// that ASID go too, more than must.
    Asid(u16),
}

/// What `Mmu::jump_space` has above the ASID: the guarded state, then the
/// entries that every ASID shares, then the number of the rights to execute
/// (`JumpRights`).
const SPACE_GUARDED: u64 = 1 << 16;
const SPACE_SHARED: u64 = 1 << 17;
const SPACE_RIGHTS: u32 = 18;

/// The rights to execute of SPRR that the jump cache keeps entries of.
const JUMP_RIGHTS: usize = 8;

/// The numbers of the rights to execute that the permission registers of SPRR
/// gave last, those of now first (`gxf::Sprr::executable`, `None` while SPRR is
/// off). macOS changes them more than once in a million instructions, and has a
/// few values of them (macos-m1 card #3866). A number is given once, so that
/// rights that lost their place never find the entries of before.
struct JumpRights {
    kept: [(Option<[u8; 16]>, u64); JUMP_RIGHTS],
    /// How many of `kept` have a number.
    count: usize,
    next: u64,
}

impl JumpRights {
    fn new(rights: Option<[u8; 16]>) -> Self {
        Self {
            kept: [(rights, 0); JUMP_RIGHTS],
            count: 1,
            next: 1,
        }
    }

    /// The rights of now are `rights`.
    fn set(&mut self, rights: Option<[u8; 16]>) {
        let kept = &self.kept[..self.count];
        if kept[0].0 == rights {
            return;
        }
        let (at, number) = match kept.iter().position(|kept| kept.0 == rights) {
            Some(at) => (at, kept[at].1),
            None => {
                self.count = (self.count + 1).min(JUMP_RIGHTS);
                self.next += 1;
                (self.count - 1, self.next - 1)
            }
        };
        self.kept.copy_within(..at, 1);
        self.kept[0] = (rights, number);
    }

    /// The number of the rights of now.
    #[inline(always)]
    fn now(&self) -> u64 {
        self.kept[0].1
    }
}

/// The most `JumpDrop`s that wait for the jump cache. One more empties it.
const JUMP_DROPS: usize = 64;

/// The first address and the count of 4K pages of the argument of a `TLBI`
/// by range (`Mmu::flush_range`). `None`: TG is 0, which names no granule.
pub fn range_of(argument: u64) -> Option<(u64, u64)> {
    let shift = match (argument >> 46) & 3 {
        1 => 12,
        2 => 14,
        3 => 16,
        _ => return None,
    };
    let scale = (argument >> 44) & 3;
    let num = (argument >> 39) & 0x1f;
    let base = argument & ((1 << 37) - 1);
    // The base is a page number of 37 bits: the address has 37 + shift
    // bits, and its top bit says which half.
    let bits = 37 + shift;
    let first = (((base << shift) << (64 - bits)) as i64 >> (64 - bits)) as u64;
    let pages = (num + 1) << (5 * scale + 1);
    Some((first, pages << (shift - PAGE_BITS)))
}

/// The translations of the guarded state of the regime that does not run
/// now (MR5 of phase macos-m1, card #2916): the guarded level's while the
/// normal one runs, and the other way round. SPRR gives a page other rights
/// at each of the two, so no entry serves both. A `genter` or a `gexit`
/// swaps them with those in use (`Mmu::flip`), and every invalidation
/// reaches both.
struct Twin {
    tlb: Tlb,
    fast: Option<Box<FastTlb>>,
    /// The controls that the entries were made under.
    made: Controls,
}

/// Drop the entries of `classes` (`entry_index`), a bit for each.
fn drop_classes(tlb: &mut Tlb, classes: u16) {
    if classes != 0 {
        tlb.drop_where(|entry| classes >> entry_index(entry.flags) & 1 != 0);
    }
}

/// Drop the entries of the mappings that hold one of the `count` pages of 4K
/// from `first`, in the bits that a `TLBI` names.
fn drop_range(tlb: &mut Tlb, first: u64, count: u64) {
    tlb.drop_where(|entry| {
        let pages = 1u64 << (u32::from(entry.span) - PAGE_BITS);
        let start = entry.page & !(pages - 1);
        start.wrapping_sub(first) & TLBI_PAGE_BITS < count
            || first.wrapping_sub(start) & TLBI_PAGE_BITS < pages
    });
}

impl Twin {
    /// `Mmu::drop_rights` for this state.
    fn drop_rights(&mut self, classes: u16) {
        drop_classes(&mut self.tlb, classes);
        if let Some(fast) = &mut self.fast {
            fast.drop_classes(classes);
        }
    }

    fn flush(&mut self) {
        self.tlb.flush();
        if let Some(fast) = &mut self.fast {
            fast.flush();
        }
    }
}

/// The translation state of one CPU: the TLB of each regime, and the
/// controls that its entries were made under.
pub struct Mmu {
    /// The TLB of the regime of now first, and that of the other regime
    /// second: a change of the regime swaps them (E6 of phase asahi), so
    /// that a lookup reads the first always.
    tlbs: [Tlb; REGIMES],
    /// The regime that the first TLB and `controls` belong to.
    regime: Regime,
    controls: Controls,
    /// The controls that the entries of the second TLB were made under: a
    /// change of the regime drops them where the controls of that regime
    /// changed meanwhile, as a hypervisor at EL2 changes those of its
    /// guest at EL1 by their `_EL12` names (E9 of phase asahi).
    other: Controls,
    asid: u16,
    /// Changes of what a virtual address translates to: every flush and
    /// every new control. What keeps a translation beside the TLB (the jump
    /// cache of the JIT, 3e DESIGN.md H6) is dropped when this moves.
    changes: u64,
    /// The changes of `changes` that leave every entry of the jump cache
    /// true (`Mmu::take`, `Mmu::flip`): it stays, as an entry of the TLB
    /// does.
    spaces: u64,
    /// What the jump cache still has to drop (card #2990), and the changes
    /// of `changes` that were put there.
    jump_drops: Vec<JumpDrop>,
    /// The rights to execute that the jump cache has entries of.
    jump_rights: JumpRights,
    /// The privileged level ran code of a page that is not global since the
    /// jump cache was emptied last: its entries get the ASID (`jump_space`).
    jump_local: bool,
    parts: u64,
    /// The flushes of every entry of the TLB (`flush`), for the measurement
    /// of MR5 (phase macos-m1, card MC6).
    flushes: u64,
    /// What the memory named its host pages when the entries took theirs
    /// (`Memory::host_mapping`).
    mapping: Option<(u64, u64)>,
    /// The fast TLB of compiled code, while the JIT is on.
    fast: Option<Box<FastTlb>>,
    /// The other guarded state of `regime`, once the CPU changed it.
    twin: Option<Box<Twin>>,
    /// PSTATE.PAN as the accesses see it (N1): the need of a privileged data
    /// access has `PAN` while it is set (`need`).
    pan: bool,
    /// The changes of PSTATE.PAN, and those that dropped entries of the
    /// fast TLB (`set_pan`): the measurement of R3.
    pan_changes: u64,
    pan_drops: u64,
}

impl Mmu {
    pub fn new(state: &State) -> Self {
        let regime = Regime::of(state);
        let controls = Controls::of(state, regime);
        let other = Controls::of(
            state,
            match regime {
                Regime::El10 => Regime::El20,
                Regime::El20 => Regime::El10,
            },
        );
        Self {
            tlbs: [Tlb::new(TLB_BITS), Tlb::new(TLB_BITS)],
            regime,
            controls,
            other,
            asid: controls.asid(),
            changes: 0,
            spaces: 0,
            jump_drops: Vec::with_capacity(JUMP_DROPS),
            jump_rights: JumpRights::new(controls.sprr.map(|sprr| sprr.executable())),
            jump_local: false,
            parts: 0,
            flushes: 0,
            mapping: None,
            fast: None,
            twin: None,
            pan: state.pan,
            pan_changes: 0,
            pan_drops: 0,
        }
    }

    /// What an access of `kind` needs of a page, made as EL0 when `user`:
    /// `needed`, and `PAN` for a data access of EL1 while PSTATE.PAN is set.
    #[inline(always)]
    pub fn need(&self, kind: Kind, user: bool) -> u8 {
        // With stage 1 off no page belongs to EL0, and PAN takes nothing
        // away, as on QEMU's `max` (the lockstep of card Y13: an `LDRAA`
        // at EL1 with PAN set and the MMU off).
        let pan = self.pan && self.controls.enabled && !user && kind != Kind::Execute;
        needed(kind, user) | if pan { PAN } else { 0 }
    }

    /// Take PSTATE.PAN (N1). The entries of the TLB hold the rights of a
    /// page for both values: `allows` reads PAN from the need. The fast TLB
    /// of compiled code does not: an EL1 entry there is a right that a
    /// privileged access had when it was filled. While PAN is set no entry
    /// of a page of EL0 goes into its EL1 tables, and a change to clear
    /// drops nothing. A change to set drops the entries of pages of EL0
    /// that went into those tables since the last one (`note_fill`), and no
    /// other: macOS clears PAN for each copy from and to a process, and a
    /// drop of everything there was 78 % of the flushes of its start (card
    /// #2980). A kernel that runs with PAN set and reaches the pages of a
    /// process through `LDTR` and `STTR` (Linux) drops nothing at its
    /// entries from EL0, where PAN is set every time. The jump cache keeps
    /// its entries: an instruction fetch does not ask PAN.
    #[inline]
    pub fn set_pan(&mut self, pan: bool) {
        if pan == self.pan {
            return;
        }
        self.pan_changes += 1;
        if pan {
            let twin = self.twin.as_mut().and_then(|twin| twin.fast.as_mut());
            for fast in self.fast.iter_mut().chain(twin) {
                self.pan_drops += u64::from(fast.drop_marked());
            }
        }
        self.pan = pan;
    }

    /// The fast TLB took an EL1 entry for the page of `va`, which has the
    /// flags `flags`: one of a page of EL0 goes at the next change of PAN to
    /// set (`set_pan`).
    #[inline(always)]
    pub fn note_fill(&mut self, flags: u8, write: bool, va: u64) {
        if flags & (flag::UR | flag::E0PD_USER) != 0
            && let Some(fast) = &mut self.fast
        {
            fast.mark(1, write, va);
        }
    }

    /// The changes of PSTATE.PAN, and the drops of the fast TLB at one.
    pub fn pan_counts(&self) -> (u64, u64) {
        (self.pan_changes, self.pan_drops)
    }

    /// Keep a fast TLB for compiled code from now on, or drop it.
    pub fn set_fast(&mut self, on: bool) {
        if on != self.fast.is_some() {
            self.fast = on.then(FastTlb::new);
            self.twin = None;
            if let Some(fast) = &mut self.fast {
                fast.switch(self.asid);
            }
        }
    }

    /// The fast TLB of compiled code, while there is one.
    #[inline(always)]
    pub fn fast(&self) -> Option<&FastTlb> {
        self.fast.as_deref()
    }

    #[inline(always)]
    pub fn fast_mut(&mut self) -> Option<&mut FastTlb> {
        self.fast.as_deref_mut()
    }

    /// Drop the write entries of the physical page of `phys` from the fast
    /// TLB, of both guarded states: the page holds translated code from now
    /// on (3e DESIGN.md H11a).
    pub fn drop_writes(&mut self, phys: u64) {
        if let Some(fast) = &mut self.fast {
            fast.drop_writes(phys);
        }
        if let Some(twin) = &mut self.twin
            && let Some(fast) = &mut twin.fast
        {
            fast.drop_writes(phys);
        }
    }

    /// Drop every entry when the memory names other host pages than those
    /// that the entries keep: an owner can put another memory under the CPU
    /// between two runs.
    #[inline]
    pub fn sync_memory<M: Memory>(&mut self, memory: &M) {
        let mapping = memory.host_mapping();
        if mapping != self.mapping {
            self.flush();
            self.mapping = mapping;
        }
    }

    /// The count of flushes of the whole TLB since the MMU was made.
    #[inline]
    pub fn flushes(&self) -> u64 {
        self.flushes
    }

    /// The count of changes of the translation (`changes`).
    #[inline]
    pub fn changes(&self) -> u64 {
        self.changes
    }

    /// The count of changes of the translation that the jump cache of the
    /// JIT must be emptied for (3e DESIGN.md H6, card J10): every change but
    /// a new table base or a new ASID, a write of the permission registers
    /// of SPRR that moves no right to execute (card #3048), a change of the
    /// guarded state (`flip`), and an invalidation that `jump_drops` holds.
    /// The jump cache tags its entries with the ASID, the guarded state and
    /// the rights to execute (`jump_space`), so that a change of any of them
    /// keeps the entries of the others, as the TLB keeps its own. A new base under the same ASID keeps
    /// them too, as it does in the TLB: the guest invalidates what it
    /// changes.
    #[inline]
    pub fn jump_changes(&self) -> u64 {
        self.changes - self.spaces - self.parts
    }

    /// The parts of the jump cache that invalidations named since the last
    /// `forget_jump_drops`. The jump cache drops them, or is emptied, before
    /// compiled code or a lookup reads it again.
    #[inline(always)]
    pub fn jump_drops(&self) -> &[JumpDrop] {
        &self.jump_drops
    }

    /// The jump cache was emptied for what `jump_changes` counts, and with
    /// it for what `jump_drops` holds.
    #[inline]
    pub fn forget_jumps(&mut self) {
        self.jump_drops.clear();
        self.jump_local = false;
    }

    /// The jump cache dropped what `jump_drops` holds.
    #[inline]
    pub fn forget_jump_drops(&mut self) {
        self.jump_drops.clear();
    }

    /// The translation changed, and the jump cache has to drop `drop` and no
    /// more. With no room for it `jump_changes` moves, which empties it.
    fn change_part(&mut self, drop: JumpDrop) {
        self.changes += 1;
        if self.jump_drops.len() < JUMP_DROPS {
            self.jump_drops.push(drop);
            self.parts += 1;
        }
    }

    /// The changes that kept the jump cache (`jump_changes`).
    pub fn spaces(&self) -> u64 {
        self.spaces
    }

    /// The ASID that the entries of the TLB are made with now.
    #[inline]
    pub fn asid(&self) -> u16 {
        self.asid
    }

    /// The tag of the entries of the jump cache that hold now for code of EL0
    /// (`user`) or of the privileged level: the ASID, the guarded state and the
    /// rights to execute. The code of a kernel is mapped global, so the
    /// privileged level has one tag for every ASID (macos-m1 card #3866), as a
    /// global entry of the TLB goes for every ASID. `note_code` watches that
    /// it is.
    #[inline]
    pub fn jump_space(&self, user: bool) -> u64 {
        let whose = if user || self.jump_local {
            self.asid.into()
        } else {
            SPACE_SHARED
        };
        whose
            | if self.controls.guarded() {
                SPACE_GUARDED
            } else {
                0
            }
            | self.jump_rights.now() << SPACE_RIGHTS
    }

    /// Every tag that `jump_space` gives for the entries of `asid`.
    pub fn jump_spaces_of(&self, asid: u16) -> impl Iterator<Item = u64> {
        self.jump_rights.kept[..self.jump_rights.count]
            .iter()
            .map(move |kept| kept.1 << SPACE_RIGHTS | u64::from(asid))
            .flat_map(|space| [space, space | SPACE_GUARDED])
    }

    /// Code is fetched from a mapping, which is `global` or not, and goes into
    /// the jump cache. The first one of the privileged level that is not
    /// global ends the tag that all ASIDs share: `changes` moves, and the
    /// caller puts nothing into the cache before it took the tag of now.
    /// `false` then.
    #[inline(always)]
    fn note_code(&mut self, user: bool, global: bool) -> bool {
        if user || global || self.jump_local {
            return true;
        }
        self.jump_local = true;
        self.changes += 1;
        self.spaces += 1;
        false
    }

    pub fn controls(&self) -> &Controls {
        &self.controls
    }

    /// Take the controls of `state`. A change of anything but the tables
    /// drops every entry: the entries hold what SCTLR, TCR and MAIR said
    /// when they were made. A new table base or a new ASID drops nothing,
    /// as on a CPU: the entries are tagged, and the guest invalidates what
    /// it changes. A change of the guarded state alone drops nothing either:
    /// each state has entries of its own (`flip`).
    #[inline]
    pub fn sync(&mut self, state: &State) {
        self.set_pan(state.pan);
        let regime = Regime::of(state);
        if regime != self.regime {
            self.switch(state, regime);
            return;
        }
        let [sctlr, tcr, ttbr0, ttbr1, mair] = regime.rows();
        let regs = &state.system.regs;
        let old = &self.controls;
        if regs[ttbr0] == old.ttbr[0]
            && regs[ttbr1] == old.ttbr[1]
            && regs[tcr] == old.tcr
            && regs[mair] == old.mair
            && regs[sctlr] & sysreg::sctlr::TRANSLATION == self.sctlr_bits()
            && state.physical_address_bits() == old.pa_bits
            && (regime == Regime::El20 || Stage2::of(state) == old.stage2)
            && crate::gxf::sprr(state, regime == Regime::El20) == old.sprr
        {
            return;
        }
        let new = Controls::of(state, regime);
        match (self.controls.sprr, new.sprr) {
            (Some(old), Some(sprr)) if old.guarded != sprr.guarded => {
                // What else changed is taken under the state of before.
                let rest = Controls {
                    sprr: Some(crate::gxf::Sprr {
                        guarded: old.guarded,
                        ..sprr
                    }),
                    ..new
                };
                if rest != self.controls {
                    self.take(rest);
                }
                self.flip(new);
            }
            _ => self.take(new),
        }
    }

    /// Take the controls `new` of the regime of now, which differ from
    /// those of now in the guarded state alone: its TLBs come into use as
    /// it left them, and those of now wait for the way back (`Twin`). A
    /// kernel with a page table monitor behind the guarded level goes there
    /// and back thousands of times a second.
    fn flip(&mut self, new: Controls) {
        self.changes += 1;
        self.spaces += 1;
        let jit = self.fast.is_some();
        let twin = self.twin.get_or_insert_with(|| {
            Box::new(Twin {
                tlb: Tlb::new(TLB_BITS),
                fast: jit.then(FastTlb::new),
                made: new,
            })
        });
        // The entries of the state that comes back were made under `made`:
        // a new table base keeps them, as in `take`, new permission registers
        // keep those whose rights are the same, anything else drops them.
        match Self::rights_changed(&twin.made, &new) {
            Some(0) => (),
            Some(classes) => twin.drop_rights(classes),
            None => twin.flush(),
        }
        std::mem::swap(&mut self.tlbs[0], &mut twin.tlb);
        std::mem::swap(&mut self.fast, &mut twin.fast);
        twin.made = std::mem::replace(&mut self.controls, new);
        if let Some(fast) = &mut self.fast {
            fast.switch(self.asid);
        }
    }

    /// Take the controls `new` of the regime of now, under the guarded state
    /// of now (`sync`). An entry of the jump cache says where the code of a
    /// PC is, and that it may be executed. New tables leave it as they leave
    /// an entry of the TLB, and so do new rights of SPRR to read and to write
    /// (card #3048), which the entries of the TLB hold and go for. New rights to
    /// execute have entries of their own (`jump_space`).
    fn take(&mut self, new: Controls) {
        self.changes += 1;
        let tables_only = Controls {
            ttbr: new.ttbr,
            ..self.controls
        } == new;
        let keeps_jumps = Controls {
            ttbr: new.ttbr,
            sprr: new.sprr,
            ..self.controls
        } == new
            && self.controls.sprr.is_some() == new.sprr.is_some();
        if keeps_jumps {
            self.spaces += 1;
        }
        if self.controls.sprr != new.sprr {
            let rights = new.sprr.map(|sprr| sprr.executable());
            self.jump_rights.set(rights);
        }
        let rights = Self::rights_changed(&self.controls, &new);
        let new_base = self.controls.ttbr != new.ttbr;
        let old = self.asid;
        self.controls = new;
        self.asid = new.asid();
        if !tables_only {
            match rights {
                Some(classes) => self.drop_rights(classes),
                None => self.drop_entries(),
            }
        }
        if let Some(fast) = &mut self.fast {
            // The fast TLB keeps a set of tables for each of the ASIDs used
            // last, each with the global entries and those of its ASID
            // (card V6), as the TLB keeps its tagged entries. A new base
            // under the same ASID drops the entries of that ASID that are
            // not global, more than the TLB drops.
            if self.asid != old {
                fast.switch(self.asid);
            } else if new_base {
                fast.drop_local();
            }
        }
        if new_base
            && self.asid == old
            && let Some(twin) = &mut self.twin
            && let Some(fast) = &mut twin.fast
        {
            fast.drop_space(old);
        }
    }

    /// The regime that the current level runs in.
    pub fn regime(&self) -> Regime {
        self.regime
    }

    /// Take the regime `regime` of `state` (E6 of phase asahi): the TLB of
    /// each regime keeps its entries, and the first TLB becomes that of
    /// the new regime. The fast TLB of compiled code and the jump cache
    /// keep no regime in their entries and are emptied: only a hypervisor
    /// with a guest at EL1 changes the regime (E9), and the regime EL2&0
    /// of a host kernel with its programs at EL0 is one regime.
    fn switch(&mut self, state: &State, regime: Regime) {
        self.tlbs.swap(0, 1);
        self.regime = regime;
        let new = Controls::of(state, regime);
        let made = std::mem::replace(&mut self.other, self.controls);
        // The entries of the TLB of the new regime were made under `made`:
        // a new table base keeps them, as in `sync`, anything else drops
        // them.
        if (Controls {
            ttbr: new.ttbr,
            ..made
        }) != new
        {
            self.tlbs[0].flush();
        }
        self.controls = new;
        self.jump_rights.set(new.sprr.map(|sprr| sprr.executable()));
        self.asid = self.controls.asid();
        self.changes += 1;
        if let Some(fast) = &mut self.fast {
            fast.flush();
            fast.switch(self.asid);
        }
        // The other guarded state was that of the regime of before.
        if let Some(twin) = &mut self.twin {
            twin.flush();
        }
    }

    /// The place in `tlbs` of the TLB of `regime`.
    fn slot(&self, regime: Regime) -> usize {
        usize::from(regime != self.regime)
    }

    fn sctlr_bits(&self) -> u64 {
        let controls = &self.controls;
        (if controls.enabled {
            sysreg::sctlr::M
        } else {
            0
        }) | (if controls.wxn { sysreg::sctlr::WXN } else { 0 })
            | (if controls.strict_alignment {
                sysreg::sctlr::A
            } else {
                0
            })
    }

    /// The physical address of `va` when the TLB holds its page with one of
    /// the bits `need`, and the access stays inside the page.
    #[inline(always)]
    pub fn hit(&self, va: u64, bytes: u64, need: u8) -> Option<(u64, u8)> {
        let entry = self.tlbs[0].lookup(va >> PAGE_BITS, self.asid)?;
        let offset = va & 0xfff;
        (allows(entry.flags as u8, need) && offset + bytes <= 0x1000)
            .then_some((entry.phys | offset, entry.flags as u8))
    }

    /// The physical address of the instruction at `pc`, which is a multiple
    /// of 4, when the TLB holds its page with one of the bits `need`, and
    /// log2 of the size of the mapping of the page.
    #[inline(always)]
    pub fn hit_fetch(&mut self, pc: u64, user: bool) -> Option<(u64, u8)> {
        let entry = self.tlbs[0].lookup(pc >> PAGE_BITS, self.asid)?;
        let found = (entry.phys | (pc & 0xfff), entry.span);
        let global = entry.global;
        allows(entry.flags as u8, needed(Kind::Execute, user)).then(|| {
            self.note_code(user, global);
            found
        })
    }

    /// log2 of the size of the mapping that the instruction at `pc`, a
    /// canonical address, was just fetched through by EL0 (`user`) or the
    /// privileged level, for an entry of the jump cache. `None`: no entry may
    /// be made, because nothing says any more whether the mapping is global, or
    /// it is the first one that is not (`note_code`).
    pub fn fetch_span(&mut self, pc: u64, user: bool) -> Option<u8> {
        let Some(entry) = self.entry(pc) else {
            return (user || self.jump_local).then_some(vmlab_hv_tcg_jit::SPAN_UNKNOWN);
        };
        self.note_code(user, entry.global).then_some(entry.span)
    }

    /// The entry of the TLB of the regime of now for the page of `va` under
    /// the ASID of now, whatever its permissions.
    pub fn entry(&self, va: u64) -> Option<Entry> {
        self.tlbs[0].lookup(va >> PAGE_BITS, self.asid).copied()
    }

    /// The entry of the page of `va` when it has one of the bits `need`, the
    /// access stays inside the page and the page is RAM that the host
    /// reaches straight (`Entry::host`).
    #[inline(always)]
    pub fn hit_host(&self, va: u64, bytes: u64, need: u8) -> Option<&Entry> {
        let entry = self.tlbs[0].lookup(va >> PAGE_BITS, self.asid)?;
        let offset = va & 0xfff;
        (entry.host != 0 && allows(entry.flags as u8, need) && offset + bytes <= 0x1000)
            .then_some(entry)
    }

    /// The entry of the page of an access of `bytes` bytes at `va` that the
    /// host reaches straight, from the TLB or from a walk. `None`: the page is
    /// not RAM that the host reaches straight, the access does not stay
    /// inside it, or it faults. The general path then finds out which.
    #[inline]
    pub fn reach_host<M: Memory>(
        &mut self,
        memory: &mut M,
        va: u64,
        bytes: u64,
        kind: Kind,
        user: bool,
    ) -> Option<Entry> {
        if let Some(entry) = self.hit_host(va, bytes, self.need(kind, user)) {
            return Some(*entry);
        }
        self.walk_host(memory, va, bytes, kind, user)
    }

    #[inline(never)]
    fn walk_host<M: Memory>(
        &mut self,
        memory: &mut M,
        va: u64,
        bytes: u64,
        kind: Kind,
        user: bool,
    ) -> Option<Entry> {
        // A page that the TLB has is refused for another reason.
        if (va & 0xfff) + bytes > 0x1000 || self.entry(va).is_some() {
            return None;
        }
        self.translate(memory, va, kind, user).ok()?;
        self.hit_host(va, bytes, self.need(kind, user)).copied()
    }

    /// The translation of the page of `va`, from the TLB or from a walk,
    /// without a permission check. A walk that succeeds fills the TLB.
    /// `kind` says whether `va` is an instruction address.
    pub fn page<M: Memory>(
        &mut self,
        memory: &mut M,
        va: u64,
        kind: Kind,
    ) -> Result<Translation, Miss> {
        // An entry is kept under the address with its tag. An instruction
        // address may keep a tag that a data address loses: then the entry
        // of the data address is not its translation.
        let execute = kind == Kind::Execute;
        let tagged = execute && !canonical(va) && self.controls.untagged(va, true) == va;
        if !tagged && let Some(entry) = self.tlbs[0].lookup(va >> PAGE_BITS, self.asid) {
            // The entry keeps what an access needs, not the attributes of an
            // address translation instruction: those walk again.
            return Ok(Self::entered(entry));
        }
        let mut translation = self.walk(memory, va, execute)?;
        // Under E0PD (N15) the half gives EL0 nothing, and an access of EL0
        // finds no right in the entry: `translate` faults it. PAN still
        // sees a page that EL0 could read (`flag::E0PD_USER`), as QEMU's
        // `max` does (the lockstep of card Y6).
        if self
            .controls
            .e0pd_faults(self.controls.untagged(va, execute))
        {
            if translation.flags & flag::UR != 0 {
                translation.flags |= flag::E0PD_USER;
            }
            translation.flags &= !(flag::UR | flag::UW | flag::UX);
        }
        // The entry keeps the host page only for the memory that the
        // entries were synchronised with.
        let host = if memory.host_mapping() == self.mapping {
            memory.host_page(translation.page & !0xfff)
        } else {
            None
        };
        self.tlbs[0].insert(Entry {
            page: va >> PAGE_BITS,
            phys: translation.page,
            host: host.map_or(0, |page| page.base),
            watch: host.map_or(0, |page| page.watch),
            asid: self.asid,
            span: translation.span,
            // The level of the descriptor rides above the permissions, the
            // index of SPRR above the level, and GP above that.
            flags: u16::from(translation.flags)
                | u16::from(translation.level) << 8
                | u16::from(translation.index) << INDEX_SHIFT
                | if translation.guarded {
                    GUARDED_ENTRY
                } else {
                    0
                },
            global: translation.global,
        });
        Ok(translation)
    }

    /// The translation that an entry of the TLB holds: what an access needs,
    /// not the attributes of an address translation instruction.
    fn entered(entry: &Entry) -> Translation {
        Translation {
            page: entry.phys,
            flags: entry.flags as u8,
            span: entry.span,
            level: (entry.flags >> 8) as u8 & 3,
            global: entry.global,
            attributes: 0,
            shareability: 0,
            guarded: entry.flags & GUARDED_ENTRY != 0,
            index: entry_index(entry.flags),
        }
    }

    /// Walk the tables for `va` and keep nothing: the descriptors that the
    /// walks read, as physical address and value, and the physical address
    /// of `va` when it has one.
    pub fn trace<M: Memory>(&self, memory: &mut M, va: u64) -> (Vec<(u64, u64)>, Option<u64>) {
        let mut seen = Vec::new();
        let mut read = |address: u64| {
            let mut bytes = [0u8; 8];
            memory.read(address, &mut bytes).ok()?;
            let value = u64::from_le_bytes(bytes);
            seen.push((address, value));
            Some(value)
        };
        // Through stage 2 too, where it is on (E9 of phase asahi): the
        // descriptors of both walks, and the physical address.
        let page = walk_stages(
            &self.controls,
            self.controls.untagged(va, false),
            true,
            &mut read,
        );
        (seen, page.ok().map(|page| page.page | (va & 0xfff)))
    }

    /// Walk the tables for `va` and keep nothing. `execute`: `va` is an
    /// instruction address.
    pub fn walk<M: Memory>(
        &self,
        memory: &mut M,
        va: u64,
        execute: bool,
    ) -> Result<Translation, Miss> {
        Self::walk_with(&self.controls, memory, va, execute)
    }

    /// As `walk`, under the controls of another regime: an address
    /// translation instruction of EL2 for the regime EL1&0 (E6 of phase
    /// asahi).
    pub fn walk_with<M: Memory>(
        controls: &Controls,
        memory: &mut M,
        va: u64,
        execute: bool,
    ) -> Result<Translation, Miss> {
        Self::walk_stages_with(controls, memory, va, execute, true)
    }

    /// As `walk_with`, with `output` as `walk_stages` takes it: false gives
    /// the IPA that stage 1 translates to (`AT S1E1R` with stage 2 on).
    pub fn walk_stages_with<M: Memory>(
        controls: &Controls,
        memory: &mut M,
        va: u64,
        execute: bool,
        output: bool,
    ) -> Result<Translation, Miss> {
        let mut host = None;
        let mut read = |address: u64| {
            let mut bytes = [0u8; 8];
            match memory.read(address, &mut bytes) {
                Ok(()) => Some(u64::from_le_bytes(bytes)),
                Err(Error::Memory(_)) => None,
                Err(error) => {
                    host = Some(error.to_string());
                    None
                }
            }
        };
        let result = walk_stages(controls, controls.untagged(va, execute), output, &mut read);
        match host {
            Some(message) => Err(Miss::Host(message)),
            None => result.map_err(Miss::Fault),
        }
    }

    /// The physical address of `va` for an access of `kind`, made as EL0
    /// when `user`.
    pub fn translate<M: Memory>(
        &mut self,
        memory: &mut M,
        va: u64,
        kind: Kind,
        user: bool,
    ) -> Result<(u64, u8), Miss> {
        // E0PD (N15): a fault at level 0 before the walk.
        if user
            && self
                .controls
                .e0pd_faults(self.controls.untagged(va, kind == Kind::Execute))
        {
            return Err(Miss::Fault(fault(FaultKind::Translation, 0)));
        }
        let need = self.need(kind, user);
        let translation = match self.page(memory, va, kind) {
            Ok(translation) => translation,
            // A fault of stage 2 at the output of stage 1 comes after the
            // permission fault of stage 1 (E9 of phase asahi).
            Err(Miss::Fault(Fault {
                stage2: Some(stage2),
                ..
            })) if !stage2.s1ptw && !allows(self.e0pd_flags(va, kind, stage2.s1_flags), need) => {
                return Err(Miss::Fault(fault(FaultKind::Permission, stage2.s1_level)));
            }
            Err(miss) => return Err(miss),
        };
        if !allows(translation.flags, need) {
            if self.controls.stage2.is_some() {
                return Err(Miss::Fault(Self::permission_fault(
                    &self.controls,
                    memory,
                    va,
                    kind,
                    need,
                )?));
            }
            return Err(Miss::Fault(fault(FaultKind::Permission, translation.level)));
        }
        Ok((translation.page | (va & 0xfff), translation.flags))
    }

    /// `flags` of stage 1 for an address `va` as `page` keeps them: under
    /// E0PD (N15) the half gives EL0 nothing.
    fn e0pd_flags(&self, va: u64, kind: Kind, flags: u8) -> u8 {
        Self::e0pd_flags_of(&self.controls, va, kind, flags)
    }

    fn e0pd_flags_of(controls: &Controls, va: u64, kind: Kind, mut flags: u8) -> u8 {
        if controls.e0pd_faults(controls.untagged(va, kind == Kind::Execute)) {
            if flags & flag::UR != 0 {
                flags |= flag::E0PD_USER;
            }
            flags &= !(flag::UR | flag::UW | flag::UX);
        }
        flags
    }

    /// The permission fault of an access of `need` to `va` that the flags
    /// of both stages together refuse (E9 of phase asahi): that of stage 1
    /// where stage 1 refuses it, else that of stage 2. The TLB keeps the
    /// flags of both together, so the stages are walked again.
    #[cold]
    pub fn permission_fault<M: Memory>(
        controls: &Controls,
        memory: &mut M,
        va: u64,
        kind: Kind,
        need: u8,
    ) -> Result<Fault, Miss> {
        let execute = kind == Kind::Execute;
        let s1 = match Self::walk_stages_with(controls, memory, va, execute, false) {
            Ok(s1) => s1,
            Err(Miss::Fault(fault)) => return Ok(fault),
            Err(miss) => return Err(miss),
        };
        if !allows(Self::e0pd_flags_of(controls, va, kind, s1.flags), need) {
            return Ok(fault(FaultKind::Permission, s1.level));
        }
        let ipa = s1.page | (va & 0xfff);
        let Some(stage2) = controls.stage2 else {
            return Ok(fault(FaultKind::Permission, s1.level));
        };
        let mut host = None;
        let mut read = |address: u64| {
            let mut bytes = [0u8; 8];
            match memory.read(address, &mut bytes) {
                Ok(()) => Some(u64::from_le_bytes(bytes)),
                Err(Error::Memory(_)) => None,
                Err(error) => {
                    host = Some(error.to_string());
                    None
                }
            }
        };
        let result = walk_stage2(&stage2, controls.pa_bits, controls.granules, ipa, &mut read);
        if let Some(message) = host {
            return Err(Miss::Host(message));
        }
        Ok(match result {
            Ok(page) => fault(FaultKind::Permission, page.level),
            Err(fault) => fault,
        }
        .in_stage2(ipa, false, s1.flags, s1.level))
    }

    /// Drop every entry of every regime.
    pub fn flush(&mut self) {
        self.changes += 1;
        self.drop_entries();
    }

    /// The classes (`entry_index`) whose rights are others under `new` than
    /// under `old`, a bit for each. `None`: the controls differ in more than
    /// the table bases and the permission registers of SPRR, or the guarded
    /// state changed, so no entry stays.
    fn rights_changed(old: &Controls, new: &Controls) -> Option<u16> {
        let same = Controls {
            ttbr: new.ttbr,
            sprr: new.sprr,
            ..*old
        } == *new;
        match (&old.sprr, &new.sprr) {
            _ if !same => None,
            (None, None) => Some(0),
            (Some(was), Some(is)) if was.guarded == is.guarded => Some(
                (0..16)
                    .filter(|&index| was.flags(index) != is.flags(index))
                    .fold(0, |classes, index| classes | 1 << index),
            ),
            _ => None,
        }
    }

    /// New permission registers: the TLB and the fast TLB lose the entries of
    /// `classes`, whose rights are others now, and keep the rest (macos-m1
    /// card #3836). Half of the writes of macOS change one of the sixteen
    /// fields. The entries of the other guarded state are looked at when it
    /// comes back (`flip`).
    fn drop_rights(&mut self, classes: u16) {
        self.flushes += 1;
        drop_classes(&mut self.tlbs[0], classes);
        if let Some(fast) = &mut self.fast {
            fast.drop_classes(classes);
        }
    }

    /// `flush` for the TLBs, without the change that the jump cache hears
    /// of.
    fn drop_entries(&mut self) {
        self.flushes += 1;
        for tlb in &mut self.tlbs {
            tlb.flush();
        }
        if let Some(fast) = &mut self.fast {
            fast.flush();
        }
        if let Some(twin) = &mut self.twin {
            twin.flush();
        }
    }

    /// Drop every entry of `regime`: what a `TLBI` by IPA, and the guest's
    /// own invalidations of everything, need of the TLB of EL1&0, whose
    /// entries hold both stages together (E9 of phase asahi).
    pub fn flush_regime(&mut self, regime: Regime) {
        let slot = self.slot(regime);
        self.changes += 1;
        self.tlbs[slot].flush();
        if slot == 0 {
            if let Some(fast) = &mut self.fast {
                fast.flush();
            }
            if let Some(twin) = &mut self.twin {
                twin.flush();
            }
        }
    }

    /// Drop the entries of the mapping that holds the address of a TLBI
    /// argument: the address bits 55 to 12 in its bits 43 to 0. `asid`: only
    /// the global entries and those of this ASID.
    pub fn flush_page(&mut self, regime: Regime, argument: u64, asid: Option<u16>) {
        self.drop_page(regime, argument, asid);
        // Without the ASID and the regime: more goes than must.
        self.change_part(JumpDrop::Pages {
            page: argument & TLBI_PAGE_BITS,
            count: 1,
        });
    }

    /// `flush_page` for the TLBs, without the change that the jump cache
    /// hears of.
    fn drop_page(&mut self, regime: Regime, argument: u64, asid: Option<u16>) {
        let slot = self.slot(regime);
        if slot == 0 {
            let asid = asid.map(|asid| self.asid_of(asid));
            self.tlbs[0].flush_page(argument, TLBI_PAGE_BITS, asid);
            if let Some(twin) = &mut self.twin {
                twin.tlb.flush_page(argument, TLBI_PAGE_BITS, asid);
            }
        } else {
            // The width of an ASID of the other regime is not at hand: both.
            self.tlbs[1].flush_page(argument, TLBI_PAGE_BITS, asid);
            if let Some(asid) = asid {
                self.tlbs[1].flush_page(argument, TLBI_PAGE_BITS, Some(asid & 0xff));
            }
        }
        // In every set, without the ASID: more goes than must.
        let twin = self.twin.as_mut().and_then(|twin| twin.fast.as_mut());
        for fast in self.fast.iter_mut().chain(twin) {
            fast.flush_page(argument & TLBI_PAGE_BITS, TLBI_PAGE_BITS);
        }
    }

    /// Drop the entries of the range of a `TLBI` by range (N11): the
    /// register of the operation holds the granule in TG (the bits 47 and
    /// 46), SCALE (45 and 44), NUM (43 to 39) and the base address in
    /// pages of that granule (36 to 0), sign-extended from its top bit for
    /// the upper half. The range is (NUM + 1) * 2^(5 * SCALE + 1) pages.
    /// A range of more than `RANGE_PAGES` pages of 4K is looked for in every
    /// entry, and takes those of every ASID (macos-m1 card #3836). A TG of 0
    /// drops every entry. More goes than must, which is always allowed. The
    /// jump cache drops no more than the range, however long it is (card #3048).
    /// `asid`: only the global entries and those of this ASID.
    pub fn flush_range(&mut self, regime: Regime, argument: u64, asid: Option<u16>) {
        let Some((first, pages)) = range_of(argument) else {
            self.flush();
            return;
        };
        if pages > RANGE_PAGES && self.slot(regime) == 0 {
            self.flushes += 1;
            let first = (first >> PAGE_BITS) & TLBI_PAGE_BITS;
            drop_range(&mut self.tlbs[0], first, pages);
            if let Some(fast) = &mut self.fast {
                fast.flush_range(first, pages, TLBI_PAGE_BITS);
            }
            if let Some(twin) = &mut self.twin {
                drop_range(&mut twin.tlb, first, pages);
                if let Some(fast) = &mut twin.fast {
                    fast.flush_range(first, pages, TLBI_PAGE_BITS);
                }
            }
        } else if pages > RANGE_PAGES {
            self.drop_entries();
        } else {
            for page in 0..pages {
                let va = first.wrapping_add(page << PAGE_BITS);
                self.drop_page(regime, (va >> PAGE_BITS) & TLBI_PAGE_BITS, asid);
            }
        }
        self.change_part(JumpDrop::Pages {
            page: (first >> PAGE_BITS) & TLBI_PAGE_BITS,
            count: pages,
        });
    }

    /// Drop the entries of an ASID that are not global.
    pub fn flush_asid(&mut self, regime: Regime, asid: u16) {
        if self.slot(regime) == 1 {
            self.changes += 1;
            self.tlbs[1].flush_asid(asid);
            self.tlbs[1].flush_asid(asid & 0xff);
            return;
        }
        let asid = self.asid_of(asid);
        self.change_part(JumpDrop::Asid(asid));
        self.tlbs[0].flush_asid(asid);
        // Only the set of that ASID holds its entries (`sync`).
        if let Some(fast) = &mut self.fast {
            fast.drop_space(asid);
        }
        if let Some(twin) = &mut self.twin {
            twin.tlb.flush_asid(asid);
            if let Some(fast) = &mut twin.fast {
                fast.drop_space(asid);
            }
        }
    }

    /// An ASID of a TLBI argument as the entries hold it: eight bits unless
    /// TCR.AS is set.
    fn asid_of(&self, asid: u16) -> u16 {
        if self.controls.tcr & TCR_AS != 0 {
            asid
        } else {
            asid & 0xff
        }
    }

    /// The count of entries that the TLBs hold.
    pub fn entries(&self) -> usize {
        let twin = self.twin.as_ref().map_or(0, |twin| twin.tlb.len());
        self.tlbs.iter().map(Tlb::len).sum::<usize>() + twin
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use vmlab_hv_tcg::FlatMemory;

    /// Translation tables in a map from physical address to descriptor.
    struct Tables {
        words: HashMap<u64, u64>,
        next: u64,
    }

    /// The descriptor bits of the tests: valid, a page at level 3, the
    /// access flag.
    const VALID: u64 = 1;
    const TABLE: u64 = 3;
    const AF: u64 = 1 << 10;
    const USER: u64 = 1 << 6;
    const READ_ONLY: u64 = 1 << 7;
    const NOT_GLOBAL: u64 = 1 << 11;
    const PXN: u64 = 1 << 53;
    const UXN: u64 = 1 << 54;

    impl Tables {
        fn new() -> Self {
            Self {
                words: HashMap::new(),
                next: 0x4000_0000,
            }
        }

        fn table(&mut self) -> u64 {
            let at = self.next;
            self.next += 0x1_0000;
            at
        }

        /// Put `descriptor` where a walk from `root` for `va` reads at
        /// `leaf`, with the tables on the way, and give the addresses of
        /// the descriptors of the path.
        fn map(
            &mut self,
            root: u64,
            granule: u32,
            input: u32,
            va: u64,
            leaf: u32,
            descriptor: u64,
        ) -> Vec<u64> {
            let (start, first_bits, stride) = geometry(granule, input);
            let va = va & ((1u64 << input) - 1);
            let mut table = root;
            let mut path = Vec::new();
            for level in start..=leaf {
                let shift = granule + stride * (3 - level);
                let bits = if level == start { first_bits } else { stride };
                let entry = table + ((va >> shift) & ((1 << bits) - 1)) * 8;
                path.push(entry);
                if level == leaf {
                    self.words.insert(entry, descriptor);
                    break;
                }
                table = match self.words.get(&entry) {
                    Some(found) => found & ADDRESS & !((1u64 << granule) - 1),
                    None => {
                        let next = self.table();
                        self.words.insert(entry, next | TABLE);
                        next
                    }
                };
            }
            path
        }

        fn walk(&self, controls: &Controls, va: u64) -> Result<Translation, Fault> {
            walk(controls, va, &mut |address| {
                Some(self.words.get(&address).copied().unwrap_or(0))
            })
        }
    }

    /// Controls with both halves of `tsz` and of the granule `granule`.
    fn controls(granule: u32, tsz: u64, ttbr: [u64; 2]) -> Controls {
        let (tg0, tg1) = match granule {
            12 => (0, 2),
            14 => (2, 1),
            _ => (1, 3),
        };
        Controls {
            enabled: true,
            wxn: false,
            strict_alignment: false,
            // IPS 5: 48 bits.
            tcr: tsz | tg0 << 14 | tsz << 16 | tg1 << 30 | 5 << 32,
            ttbr,
            mair: 0x0000_0000_0000_04ff,
            pa_bits: 48,
            granules: 1 << 12 | 1 << 14 | 1 << 16,
            e0pd: false,
            bti: false,
            sprr: None,
            stage2: None,
        }
    }

    fn fault_of(kind: FaultKind, level: u8) -> Result<Translation, Fault> {
        Err(Fault::new(kind, level))
    }

    #[test]
    fn a_tlbi_range_names_its_first_address_and_its_pages() {
        // TG 4K, SCALE 0, NUM 1: (1 + 1) * 2 pages from the page of the
        // base.
        assert_eq!(range_of(1 << 46 | 1 << 39 | 0x123), Some((0x12_3000, 4)));
        // TG 64K, SCALE 1, NUM 0: 64 pages of 64K, 1,024 pages of 4K.
        assert_eq!(range_of(3 << 46 | 1 << 44 | 0x10), Some((0x10_0000, 1024)));
        // The top bit of the base is the half: sign-extended from bit 48.
        let upper = 1 << 46 | (0xffff_ff80_0000_0000u64 >> 12) & ((1 << 37) - 1);
        assert_eq!(range_of(upper), Some((0xffff_ff80_0000_0000, 2)));
        // TG 0 names no granule.
        assert_eq!(range_of(0x123), None);
    }

    #[test]
    fn pan_takes_away_a_privileged_data_access_to_a_page_of_el0() {
        let user = flag::PR | flag::PW | flag::UR | flag::UW;
        let kernel = flag::PR | flag::PW;
        assert!(allows(user, needed(Kind::Read, false)));
        assert!(!allows(user, needed(Kind::Read, false) | PAN));
        assert!(!allows(user, needed(Kind::Write, false) | PAN));
        assert!(allows(kernel, needed(Kind::Write, false) | PAN));
        assert!(allows(user, needed(Kind::Read, true)));
        // An execute-only page of EL0 keeps EL1's reads under PAN.
        assert!(allows(flag::PR | flag::UX, needed(Kind::Read, false) | PAN));
        // A page that E0PD took from EL0 is still one of EL0 for PAN.
        let taken = kernel | flag::E0PD_USER;
        assert!(allows(taken, needed(Kind::Read, false)));
        assert!(!allows(taken, needed(Kind::Read, false) | PAN));
        assert!(!allows(taken, needed(Kind::Read, true)));
    }

    #[test]
    fn the_shape_of_a_walk_follows_from_the_granule_and_the_input_size() {
        // First level, bits of the first level, bits of the others.
        assert_eq!(geometry(12, 48), (0, 9, 9));
        assert_eq!(geometry(12, 39), (1, 9, 9));
        assert_eq!(geometry(12, 31), (1, 1, 9));
        assert_eq!(geometry(12, 25), (2, 4, 9));
        assert_eq!(geometry(14, 48), (0, 1, 11));
        assert_eq!(geometry(14, 47), (1, 11, 11));
        assert_eq!(geometry(14, 36), (2, 11, 11));
        assert_eq!(geometry(14, 25), (3, 11, 11));
        assert_eq!(geometry(16, 48), (1, 6, 13));
        assert_eq!(geometry(16, 42), (2, 13, 13));
        assert_eq!(geometry(16, 29), (3, 13, 13));
        assert_eq!(geometry(16, 25), (3, 9, 13));
    }

    #[test]
    fn a_page_and_a_block_of_each_granule_translate() {
        // Granule, the level of a block, the bytes of a block.
        for (granule, block_level, block) in [
            (12u32, 2u32, 1u64 << 21),
            (14, 2, 1 << 25),
            (16, 2, 1 << 29),
        ] {
            for tsz in [16u64, 20, 25, 30] {
                let input = 64 - tsz as u32;
                let mut tables = Tables::new();
                let roots = [tables.table(), tables.table()];
                let controls = controls(granule, tsz, roots);
                let page = 1u64 << granule;
                // A page in the lower half and one in the upper half.
                let low = 3 * block + 5 * page;
                let high = (u64::MAX << input) + 2 * block + 7 * page;
                tables.map(roots[0], granule, input, low, 3, 0x8000_0000 | TABLE | AF);
                tables.map(
                    roots[1],
                    granule,
                    input,
                    high,
                    3,
                    0x9000_0000 | TABLE | AF | NOT_GLOBAL,
                );
                // An address in the upper half of the page: the 4K page of
                // the result is the one that holds it.
                let offset = page / 2 + 0x234;
                let found = tables.walk(&controls, low + offset).unwrap();
                assert_eq!(
                    found.page,
                    0x8000_0000 + (offset & !0xfff),
                    "{granule} {tsz}"
                );
                assert_eq!(
                    (found.span, found.level, found.global),
                    (granule as u8, 3, true)
                );
                let found = tables.walk(&controls, high + page - 1).unwrap();
                assert_eq!(found.page, 0x9000_0000 + ((page - 1) & !0xfff));
                assert!(!found.global);
                // A block: the address bits below its size come from the
                // virtual address, whatever the descriptor holds there.
                let at = 5 * block;
                if at >> input == 0 {
                    tables.map(
                        roots[0],
                        granule,
                        input,
                        at,
                        block_level,
                        0x40_0000_0000 | 0x1f_f000 | VALID | AF,
                    );
                    let found = tables.walk(&controls, at + 0x12_3456).unwrap();
                    assert_eq!(found.page, 0x40_0000_0000 + 0x12_3000);
                    assert_eq!(
                        (u64::from(found.span), found.level),
                        (u64::from(block.trailing_zeros()), 2)
                    );
                }
                // An address between the two halves is in neither.
                assert_eq!(
                    tables.walk(&controls, 1 << input),
                    fault_of(FaultKind::Translation, 0)
                );
                assert_eq!(
                    tables.walk(&controls, !(1 << input)),
                    fault_of(FaultKind::Translation, 0)
                );
            }
        }
        // The 4K granule has a block of 1 GiB at level 1 too.
        let mut tables = Tables::new();
        let roots = [tables.table(), tables.table()];
        let controls = controls(12, 25, roots);
        tables.map(roots[0], 12, 39, 3 << 30, 1, 0x80_0000_0000 | VALID | AF);
        let found = tables.walk(&controls, (3 << 30) + 0x1234_5678).unwrap();
        assert_eq!(
            (found.page, found.span, found.level),
            (0x80_1234_5000, 30, 1)
        );
    }

    #[test]
    fn each_fault_names_its_level() {
        let mut tables = Tables::new();
        let roots = [tables.table(), tables.table()];
        let mut controls = controls(12, 16, roots);
        let va = 0x7f_1234_5000u64;
        let path = tables.map(roots[0], 12, 48, va, 3, 0x8000_0000 | TABLE | AF);
        assert_eq!(path.len(), 4);
        assert!(tables.walk(&controls, va).is_ok());
        let saved: Vec<u64> = path.iter().map(|entry| tables.words[entry]).collect();
        for (level, entry) in path.iter().enumerate() {
            let level = level as u8;
            // No valid descriptor.
            tables.words.insert(*entry, saved[level as usize] & !VALID);
            assert_eq!(
                tables.walk(&controls, va),
                fault_of(FaultKind::Translation, level)
            );
            // An address above the output size, in a table descriptor and
            // in the page descriptor.
            tables.words.insert(*entry, saved[level as usize] | 1 << 47);
            controls.tcr = controls.tcr & !(7 << 32) | 2 << 32;
            assert_eq!(
                tables.walk(&controls, va),
                fault_of(FaultKind::AddressSize, level)
            );
            controls.tcr = controls.tcr & !(7 << 32) | 5 << 32;
            tables.words.insert(*entry, saved[level as usize]);
        }
        // The descriptor of level 3 with the bit 1 clear is no page, and a
        // block at level 0 is no block.
        tables.words.insert(path[3], saved[3] & !2);
        assert_eq!(
            tables.walk(&controls, va),
            fault_of(FaultKind::Translation, 3)
        );
        tables.words.insert(path[3], saved[3] & !AF);
        assert_eq!(
            tables.walk(&controls, va),
            fault_of(FaultKind::AccessFlag, 3)
        );
        tables.words.insert(path[3], saved[3]);
        tables.words.insert(path[0], 0x8000_0000 | VALID | AF);
        assert_eq!(
            tables.walk(&controls, va),
            fault_of(FaultKind::Translation, 0)
        );
        tables.words.insert(path[0], saved[0]);
        // A table base above the output size is a fault of level 0.
        controls.ttbr[0] |= 1 << 40;
        controls.tcr = controls.tcr & !(7 << 32) | 2 << 32;
        assert_eq!(
            tables.walk(&controls, va),
            fault_of(FaultKind::AddressSize, 0)
        );
        controls.ttbr[0] = roots[0];
        // A half that TCR.EPD closes, and a size that Armv8.0 does not have.
        controls.tcr |= 1 << 7;
        assert_eq!(
            tables.walk(&controls, va),
            fault_of(FaultKind::Translation, 0)
        );
        controls.tcr &= !(1 << 7);
        for tsz in [0u64, 15, 40, 63] {
            let mut odd = controls;
            odd.tcr = odd.tcr & !0x3f | tsz;
            assert_eq!(
                tables.walk(&odd, 0x1000),
                fault_of(FaultKind::Translation, 0),
                "{tsz}"
            );
        }
        // Memory that holds no descriptor.
        let result = walk(&controls, va, &mut |address| {
            (address != path[2]).then(|| tables.words.get(&address).copied().unwrap_or(0))
        });
        assert_eq!(result, fault_of(FaultKind::ExternalOnWalk, 2));
    }

    #[test]
    fn the_status_codes_are_those_of_the_syndrome() {
        let status = |kind, level| Fault::new(kind, level).status();
        assert_eq!(status(FaultKind::AddressSize, 0), 0x00);
        assert_eq!(status(FaultKind::AddressSize, 3), 0x03);
        assert_eq!(status(FaultKind::Translation, 2), 0x06);
        assert_eq!(status(FaultKind::AccessFlag, 3), 0x0b);
        assert_eq!(status(FaultKind::Permission, 1), 0x0d);
        assert_eq!(status(FaultKind::ExternalOnWalk, 3), 0x17);
        assert_eq!(Fault::EXTERNAL.status(), 0x10);
        assert_eq!(Fault::ALIGNMENT.status(), 0x21);
    }

    /// SPRR (phase asahi N21, card Z18): the four bits of a leaf are the
    /// index of a field of the permission registers, which give the rights
    /// in place of the fixed function, the guarded half for a guarded
    /// level; WXN does not act, and neither does what a table on the way
    /// takes away.
    #[test]
    fn with_sprr_the_rights_come_from_the_field_of_the_index_of_the_leaf() {
        use crate::gxf::{EL_RIGHTS, GL_RIGHTS, Sprr};
        let mut tables = Tables::new();
        let roots = [tables.table(), tables.table()];
        let va = 0x1234_5000u64;
        let path = tables.map(roots[0], 12, 48, va, 3, 0);
        // Field i of EL1's register is the value i, of EL0's 15 - i.
        let identity = (0..16u64).fold(0, |register, i| register | i << (4 * i));
        let reversed = (0..16u64).fold(0, |register, i| register | (15 - i) << (4 * i));
        for guarded in [false, true] {
            let mut controls = controls(12, 16, roots);
            controls.wxn = true;
            controls.sprr = Some(Sprr {
                privileged: identity,
                user: reversed,
                guarded,
                user_guarded: false,
            });
            for index in 0..16usize {
                let bit =
                    |n: usize, descriptor: u64| if index >> n & 1 != 0 { descriptor } else { 0 };
                let leaf = bit(3, READ_ONLY) | bit(2, USER) | bit(1, UXN) | bit(0, PXN);
                tables
                    .words
                    .insert(path[3], 0x8000_0000 | TABLE | AF | leaf);
                let flags = tables.walk(&controls, va).unwrap().flags & 0x3f;
                let privileged = if guarded {
                    GL_RIGHTS[index]
                } else {
                    EL_RIGHTS[index]
                };
                assert_eq!(
                    flags,
                    privileged | EL_RIGHTS[15 - index] << 3,
                    "index {index:04b}, guarded {guarded}"
                );
            }
            // No bit of a table changes the index of the leaf (card #3688):
            // PXNTable, UXNTable and the two of APTable, alone and together.
            let old = tables.words[&path[1]];
            for index in 0..16usize {
                let bit =
                    |n: usize, descriptor: u64| if index >> n & 1 != 0 { descriptor } else { 0 };
                let leaf = bit(3, READ_ONLY) | bit(2, USER) | bit(1, UXN) | bit(0, PXN);
                tables
                    .words
                    .insert(path[3], 0x8000_0000 | TABLE | AF | leaf);
                tables.words.insert(path[1], old);
                let plain = tables.walk(&controls, va).unwrap().flags;
                for taken in 1..16u64 {
                    tables.words.insert(path[1], old | taken << 59);
                    assert_eq!(
                        tables.walk(&controls, va).unwrap().flags,
                        plain,
                        "index {index:04b}, table bits {taken:04b}, guarded {guarded}"
                    );
                }
            }
            tables.words.insert(path[1], old);
        }
    }

    /// The stop G1561 of phase macos-m1 (card #3688): the guarded EL0 clears
    /// a page that its guarded level gave it, by the index that its register
    /// opens for writes. The page is mapped through a table with PXNTable,
    /// as the memory is that the guest maps early, and the write is allowed
    /// there as it is under a table without the bit.
    #[test]
    fn the_guarded_el0_writes_its_page_under_a_table_that_takes_execution_away() {
        use crate::gxf::Sprr;
        const PXN_TABLE: u64 = 1 << 59;
        let mut tables = Tables::new();
        let roots = [tables.table(), tables.table()];
        let va = 0x1234_4000u64;
        // The index 4: AP[1] alone. Only it is read and written guarded.
        let path = tables.map(roots[0], 14, 47, va, 3, 0x8000_0000 | TABLE | AF | USER);
        let mut controls = controls(14, 17, roots);
        controls.sprr = Some(Sprr {
            privileged: 0,
            user: 0xc << (4 * 4),
            guarded: true,
            user_guarded: true,
        });
        let rights = flag::UR | flag::UW;
        assert_eq!(tables.walk(&controls, va).unwrap().flags & 0x3f, rights);
        let table = path[path.len() - 2];
        *tables.words.get_mut(&table).unwrap() |= PXN_TABLE;
        assert_eq!(tables.walk(&controls, va).unwrap().flags & 0x3f, rights);
    }

    #[test]
    fn the_permissions_follow_the_descriptor_the_tables_and_wxn() {
        let mut tables = Tables::new();
        let roots = [tables.table(), tables.table()];
        let mut controls = controls(12, 16, roots);
        let va = 0x1234_5000u64;
        let path = tables.map(roots[0], 12, 48, va, 3, 0);
        let flags = |tables: &mut Tables, controls: &Controls, leaf: u64, table: u64| {
            tables
                .words
                .insert(path[3], 0x8000_0000 | TABLE | AF | leaf);
            let old = tables.words[&path[1]];
            tables
                .words
                .insert(path[1], old & 0x07ff_ffff_ffff_ffff | table);
            tables.walk(controls, va).unwrap().flags & 0x3f
        };
        use flag::{PR, PW, PX, UR, UW, UX};
        // AP: EL1 only, both, EL1 read-only, both read-only.
        assert_eq!(flags(&mut tables, &controls, 0, 0), PR | PW | PX | UX);
        // What EL0 can write, EL1 does not execute.
        assert_eq!(
            flags(&mut tables, &controls, USER, 0),
            PR | PW | UR | UW | UX
        );
        assert_eq!(flags(&mut tables, &controls, READ_ONLY, 0), PR | PX | UX);
        assert_eq!(
            flags(&mut tables, &controls, USER | READ_ONLY, 0),
            PR | PX | UR | UX
        );
        // UXN and PXN.
        assert_eq!(
            flags(&mut tables, &controls, USER | READ_ONLY | UXN, 0),
            PR | PX | UR
        );
        assert_eq!(
            flags(&mut tables, &controls, USER | READ_ONLY | PXN, 0),
            PR | UR | UX
        );
        // A table descriptor takes away: EL0 (bit 61), writes (62),
        // execution at EL0 (60) and at EL1 (59).
        assert_eq!(
            flags(&mut tables, &controls, USER, 1 << 61),
            PR | PW | PX | UX
        );
        assert_eq!(
            flags(&mut tables, &controls, USER, 1 << 62),
            PR | PX | UR | UX
        );
        assert_eq!(
            flags(&mut tables, &controls, USER | READ_ONLY, 1 << 60),
            PR | PX | UR
        );
        assert_eq!(
            flags(&mut tables, &controls, USER | READ_ONLY, 1 << 59),
            PR | UR | UX
        );
        // With TCR.HPD0 it takes nothing away, as on QEMU.
        controls.tcr |= 1 << 41;
        assert_eq!(
            flags(&mut tables, &controls, USER, 0xf << 59),
            PR | PW | UR | UW | UX
        );
        controls.tcr &= !(1 << 41);
        // WXN: what a level can write, it does not execute.
        controls.wxn = true;
        assert_eq!(flags(&mut tables, &controls, 0, 0), PR | PW | UX);
        assert_eq!(flags(&mut tables, &controls, USER, 0), PR | PW | UR | UW);
        assert_eq!(
            flags(&mut tables, &controls, USER | READ_ONLY, 0),
            PR | PX | UR | UX
        );
        controls.wxn = false;
        // The memory type comes from the byte of MAIR that the descriptor
        // selects: the index 1 is Device memory here.
        tables
            .words
            .insert(path[3], 0x8000_0000 | TABLE | AF | 1 << 2 | 3 << 8);
        let found = tables.walk(&controls, va).unwrap();
        assert_ne!(found.flags & flag::DEVICE, 0);
        assert_eq!((found.attributes, found.shareability), (0x04, 3));
        // What an access needs.
        assert_eq!(needed(Kind::Read, false), PR);
        assert_eq!(needed(Kind::Write, true), UW);
        assert_eq!(needed(Kind::Execute, true), UX);
    }

    /// A CPU whose ASIDs have eight bits ignores TCR.AS (card #3408): the
    /// Arm architecture has it RES0 there. `apple-m1` is such a CPU.
    #[test]
    fn tcr_as_counts_only_on_a_cpu_with_asids_of_16_bits() {
        for (model, asid) in [
            (&sysreg::APPLE_M1_ICESTORM, 0x12),
            (&sysreg::APPLE_M1_FIRESTORM, 0x12),
            (&sysreg::V8_5, 0xab12),
        ] {
            let mut state = State::reset_as(0, model);
            for (regime, tcr, ttbr) in [
                (Regime::El10, "TCR_EL1", "TTBR0_EL1"),
                (Regime::El20, "TCR_EL2", "TTBR0_EL2"),
            ] {
                state.system.regs[sysreg::index(tcr)] = TCR_AS;
                state.system.regs[sysreg::index(ttbr)] = 0xab12 << 48;
                assert_eq!(Controls::of(&state, regime).asid(), asid, "{}", model.name);
            }
        }
    }

    #[test]
    fn the_controls_give_the_asid_the_tags_and_the_sizes() {
        let mut controls = controls(12, 16, [0xab12 << 48, 0xcd34 << 48]);
        // Eight bits of TTBR0 until TCR.AS and TCR.A1 say otherwise.
        assert_eq!(controls.asid(), 0x12);
        controls.tcr |= 1 << 36;
        assert_eq!(controls.asid(), 0xab12);
        controls.tcr |= 1 << 22;
        assert_eq!(controls.asid(), 0xcd34);
        // TBI0: the top byte of a lower address is ignored.
        let low = 0x5a00_1234_5678_9000u64;
        let high = 0x5aff_1234_5678_9000u64;
        assert_eq!(controls.untagged(low, false), low);
        controls.tcr |= 1 << 37;
        assert_eq!(controls.untagged(low, false), 0x0000_1234_5678_9000);
        assert_eq!(controls.untagged(high, false), high);
        controls.tcr |= 1 << 38;
        assert_eq!(controls.untagged(high, false), 0xffff_1234_5678_9000);
        assert_eq!((controls.tbi(), controls.tbi_of_instructions()), (3, 3));
        // TBID0, as QEMU has it: not for an instruction address.
        controls.tcr |= 1 << 51;
        assert_eq!(controls.tbi_of_instructions(), 2);
        assert_eq!(controls.untagged(low, true), low);
        assert_eq!(controls.untagged(low, false), 0x0000_1234_5678_9000);
        assert!(canonical(0xffff_8000_0000_0000) && canonical(0x7f_ffff_ffff_ffff));
        assert!(!canonical(low) && !canonical(0x00ff_0000_0000_0000));
        // The output size: IPS, and at most what the CPU has.
        for (ips, bits) in [
            (0u64, 32),
            (1, 36),
            (2, 40),
            (3, 42),
            (4, 44),
            (5, 48),
            (6, 48),
            (7, 48),
        ] {
            controls.tcr = controls.tcr & !(7 << 32) | ips << 32;
            assert_eq!(controls.output_bits(), bits);
        }
        // A granule that the CPU does not have is replaced.
        controls.granules = 1 << 12;
        assert_eq!(
            (
                controls.supported(12),
                controls.supported(16),
                controls.supported(14)
            ),
            (12, 12, 12)
        );
        controls.granules = 1 << 14 | 1 << 16;
        assert_eq!((controls.supported(12), controls.supported(14)), (16, 14));
    }

    #[test]
    fn without_stage_1_an_address_is_its_physical_address_in_device_memory() {
        let mut controls = controls(12, 16, [0, 0]);
        controls.enabled = false;
        controls.pa_bits = 40;
        let found = walk(&controls, 0x12_3456_7abc, &mut |_| None).unwrap();
        assert_eq!(found.page, 0x12_3456_7000);
        assert_eq!(found.flags, 0x3f | flag::DEVICE);
        assert!(found.global);
        assert_eq!(
            walk(&controls, 1 << 40, &mut |_| None),
            fault_of(FaultKind::AddressSize, 0)
        );
    }

    #[test]
    fn par_holds_the_address_and_the_attributes_or_the_fault() {
        let page = Translation {
            page: 0x40_1234_5000,
            flags: 0x3f,
            span: 12,
            level: 3,
            global: true,
            attributes: 0xff,
            shareability: 3,
            guarded: false,
            index: 0,
        };
        assert_eq!(par_of(&page), 0xff00_0040_1234_5b80);
        // Device memory, and memory that is not cached, read as outer
        // shareable.
        assert_eq!(
            par_of(&Translation {
                attributes: 0x04,
                ..page
            }),
            0x0400_0040_1234_5b00
        );
        assert_eq!(
            par_of(&Translation {
                attributes: 0x44,
                ..page
            }),
            0x4400_0040_1234_5b00
        );
        assert_eq!(par_fault(Fault::new(FaultKind::Translation, 2)), 0x80d);
        assert_eq!(par_fault(Fault::new(FaultKind::Permission, 3)), 0x81f);
    }

    /// A memory with one page mapped at `va` through tables of the 4K
    /// granule, and the state that names them.
    fn mapped(va: u64, leaf: u64) -> (FlatMemory, State, Vec<u64>) {
        const BASE: u64 = 0x4000_0000;
        let mut tables = Tables::new();
        let roots = [tables.table(), tables.table()];
        let path = tables.map(roots[0], 12, 48, va, 3, leaf);
        let mut memory = FlatMemory::new(BASE, vec![0u8; 0x10_0000]);
        for (address, value) in &tables.words {
            memory.write(*address, &value.to_le_bytes()).unwrap();
        }
        let mut state = State::reset(BASE);
        state.system.regs[reg::TTBR0_EL1] = roots[0] | 7 << 48;
        state.system.regs[reg::TTBR1_EL1] = roots[1];
        state.system.regs[reg::TCR_EL1] = 16 | 16 << 16 | 2 << 30 | 2 << 32;
        state.system.regs[reg::MAIR_EL1] = 0xff;
        state.system.regs[reg::SCTLR_EL1] |= sysreg::sctlr::M;
        (memory, state, path)
    }

    #[test]
    fn the_tlb_keeps_a_translation_until_it_is_invalidated() {
        let va = 0x7f_0000_3000u64;
        let leaf = 0x4008_0000 | TABLE | AF | NOT_GLOBAL;
        let (mut memory, mut state, path) = mapped(va, leaf);
        let mut mmu = Mmu::new(&state);
        assert_eq!(mmu.entries(), 0);
        assert_eq!(mmu.hit(va + 8, 8, flag::PR), None);
        assert_eq!(
            mmu.translate(&mut memory, va + 8, Kind::Read, false),
            Ok((0x4008_0008, flag::PR | flag::PW | flag::PX | flag::UX))
        );
        assert_eq!(mmu.entries(), 1);
        assert!(mmu.hit(va + 8, 8, flag::PR).is_some());
        // An access that leaves the page, or lacks the permission, is no hit.
        assert_eq!(mmu.hit(va + 0xffc, 8, flag::PR), None);
        assert_eq!(mmu.hit(va, 8, flag::UR), None);
        assert_eq!(
            mmu.translate(&mut memory, va, Kind::Read, true),
            Err(Miss::Fault(Fault::new(FaultKind::Permission, 3)))
        );
        // The descriptor changes, and the TLB still holds the old one.
        memory
            .write(
                path[3],
                &(0x4009_0000u64 | TABLE | AF | NOT_GLOBAL).to_le_bytes(),
            )
            .unwrap();
        assert_eq!(
            mmu.translate(&mut memory, va, Kind::Read, false).unwrap().0,
            0x4008_0000
        );
        // A TLBI of another ASID leaves an entry that is not global.
        mmu.flush_page(Regime::El10, va >> 12 | 9 << 48, Some(9));
        mmu.flush_asid(Regime::El10, 9);
        assert_eq!(mmu.entries(), 1);
        mmu.flush_page(Regime::El10, va >> 12 | 7 << 48, Some(7));
        assert_eq!(mmu.entries(), 0);
        assert_eq!(
            mmu.translate(&mut memory, va, Kind::Read, false).unwrap().0,
            0x4009_0000
        );
        mmu.flush_asid(Regime::El10, 7);
        assert_eq!(mmu.entries(), 0);
        // A new ASID finds no entry of the old one, and drops none.
        mmu.translate(&mut memory, va, Kind::Read, false).unwrap();
        state.system.regs[reg::TTBR0_EL1] =
            state.system.regs[reg::TTBR0_EL1] & 0xffff_ffff_ffff | 8 << 48;
        mmu.sync(&state);
        assert_eq!(mmu.entries(), 1);
        assert_eq!(mmu.hit(va, 8, flag::PR), None);
        // A fault is never kept.
        memory.write(path[3], &0u64.to_le_bytes()).unwrap();
        assert!(mmu.translate(&mut memory, va, Kind::Read, false).is_err());
        memory.write(path[3], &leaf.to_le_bytes()).unwrap();
        assert!(mmu.translate(&mut memory, va, Kind::Read, false).is_ok());
        // A change of a control register drops everything.
        assert!(mmu.entries() >= 1);
        state.system.regs[reg::MAIR_EL1] = 0x44;
        mmu.sync(&state);
        assert_eq!(mmu.entries(), 0);
        // A walk that the memory does not hold a descriptor for.
        state.system.regs[reg::TTBR0_EL1] = 0x7000_0000;
        mmu.sync(&state);
        assert_eq!(
            mmu.translate(&mut memory, va, Kind::Read, false),
            Err(Miss::Fault(Fault::new(FaultKind::ExternalOnWalk, 0)))
        );
    }

    /// Card J10 and card #3048: the jump cache of the JIT is kept across a new
    /// table base and a new ASID, and emptied by every other change.
    #[test]
    fn a_new_table_base_keeps_the_jump_cache() {
        let va = 0x7f_0000_3000u64;
        let (_, mut state, _) = mapped(va, 0x4008_0000 | TABLE | AF | NOT_GLOBAL);
        let mut mmu = Mmu::new(&state);
        assert_eq!(mmu.asid(), 7);
        let ttbr0 = state.system.regs[reg::TTBR0_EL1] & 0xffff_ffff_ffff;
        let mut switch = |mmu: &mut Mmu, base: u64, asid: u64| {
            state.system.regs[reg::TTBR0_EL1] = base | asid << 48;
            mmu.sync(&state);
            (mmu.changes(), mmu.jump_changes())
        };
        // Another base and another ASID: a change, which keeps the cache.
        let (changes, jumps) = (mmu.changes(), mmu.jump_changes());
        assert_eq!(switch(&mut mmu, ttbr0 + 0x1000, 8), (changes + 1, jumps));
        assert_eq!(mmu.asid(), 8);
        // Back to the first space.
        assert_eq!(switch(&mut mmu, ttbr0, 7), (changes + 2, jumps));
        // The same ASID with another base: the TLB keeps its entries.
        assert_eq!(switch(&mut mmu, ttbr0 + 0x2000, 7), (changes + 3, jumps));
        // The same ASID with the same base is no change.
        assert_eq!(switch(&mut mmu, ttbr0 + 0x2000, 7), (changes + 3, jumps));
        // A new ASID under the same base keeps it too.
        assert_eq!(switch(&mut mmu, ttbr0 + 0x2000, 9), (changes + 4, jumps));
        assert_eq!(mmu.spaces(), 4);
        // A TLBI that names all of the regime empties it, and so does a
        // change of a control.
        mmu.flush_regime(Regime::El10);
        assert_eq!(mmu.jump_changes(), jumps + 1);
        mmu.flush();
        assert_eq!(mmu.jump_changes(), jumps + 2);
        state.system.regs[reg::MAIR_EL1] = 0x44;
        state.system.regs[reg::TTBR0_EL1] = ttbr0 | 3 << 48;
        mmu.sync(&state);
        assert_eq!(mmu.jump_changes(), jumps + 3);
    }

    /// Card #2990: an invalidation that names pages or an ASID says what the
    /// jump cache drops, and one whose reach is not clear, or that finds no
    /// room, empties it.
    #[test]
    fn an_invalidation_names_the_part_of_the_jump_cache_that_goes() {
        let va = 0x7f_0000_3000u64;
        let page = va >> 12;
        let (_, state, _) = mapped(va, 0x4008_0000 | TABLE | AF | NOT_GLOBAL);
        let mut mmu = Mmu::new(&state);
        let (changes, jumps) = (mmu.changes(), mmu.jump_changes());
        mmu.flush_page(Regime::El10, page | 9 << 48, Some(9));
        // A range of 2 * 2^1 pages of 4K, and of 2^1 pages of 16K.
        let base = |granule: u64, num: u64, shift: u32| granule << 46 | num << 39 | va >> shift;
        mmu.flush_range(Regime::El10, base(1, 1, 12), None);
        mmu.flush_range(Regime::El10, base(2, 0, 14), Some(7));
        // TCR.AS is clear in this state: eight bits of the ASID.
        let asid = mmu.asid_of(0x107);
        mmu.flush_asid(Regime::El10, 0x107);
        let pages = |page, count| JumpDrop::Pages { page, count };
        assert_eq!(
            mmu.jump_drops(),
            [
                pages(page, 1),
                pages(page, 4),
                pages(page & !3, 8),
                JumpDrop::Asid(asid)
            ]
        );
        // Each is a change, so that no miss is served across it.
        assert_eq!((mmu.changes(), mmu.jump_changes()), (changes + 4, jumps));
        mmu.forget_jump_drops();
        // A range past the limit takes every entry of the TLB, and of the
        // jump cache its own pages (card #3048).
        let (flushes, changes) = (mmu.flushes(), mmu.changes());
        mmu.flush_range(Regime::El10, 1 << 46 | 3 << 44 | page, None);
        assert_eq!(mmu.jump_drops(), [pages(page, 1 << 16)]);
        assert_eq!((mmu.flushes(), mmu.changes()), (flushes + 1, changes + 1));
        assert_eq!(mmu.jump_changes(), jumps);
        mmu.forget_jump_drops();
        // A range without a granule, a regime, and the ASID of the regime
        // that does not run.
        type Drop = fn(&mut Mmu);
        let whole: [Drop; 3] = [
            |mmu| mmu.flush_range(Regime::El10, 0, None),
            |mmu| mmu.flush_regime(Regime::El10),
            |mmu| mmu.flush_asid(Regime::El20, 7),
        ];
        for (n, drop) in whole.into_iter().enumerate() {
            drop(&mut mmu);
            assert_eq!(mmu.jump_changes(), jumps + n as u64 + 1);
            assert!(mmu.jump_drops().is_empty());
        }
        let jumps = mmu.jump_changes();
        for _ in 0..JUMP_DROPS {
            mmu.flush_page(Regime::El10, page, None);
        }
        assert_eq!(mmu.jump_changes(), jumps);
        mmu.flush_page(Regime::El10, page + 1, None);
        assert_eq!(mmu.jump_changes(), jumps + 1);
    }

    /// `mapped` at EL1 of `apple-m1` with SPRR on: the page of `va` can be
    /// read and executed at the normal level and read and written at the
    /// guarded one (the value 1101 of the field of the leaf's index).
    fn mapped_sprr(va: u64) -> (FlatMemory, State) {
        let (memory, plain, _) = mapped(va, 0x4008_0000 | TABLE | AF | NOT_GLOBAL);
        let mut state = State::reset_as(0x4000_0000, &sysreg::APPLE_M1_ICESTORM);
        for name in [
            reg::TTBR0_EL1,
            reg::TTBR1_EL1,
            reg::TCR_EL1,
            reg::MAIR_EL1,
            reg::SCTLR_EL1,
        ] {
            state.system.regs[name] = plain.system.regs[name];
        }
        state.context.el = 1;
        state.gxf.sprr_config = crate::gxf::config::EN;
        state.gxf.perm[crate::gxf::perm::EL1] = 0xd;
        (memory, state)
    }

    /// MR5 (card #2916): a change of the guarded state drops no entry, each
    /// state has the rights of its own, and the jump cache is kept under a
    /// tag of the state.
    #[test]
    fn each_guarded_state_keeps_its_entries_across_the_way_there_and_back() {
        let va = 0x7f_0000_3000u64;
        let (mut memory, mut state) = mapped_sprr(va);
        let mut mmu = Mmu::new(&state);
        let normal = flag::PR | flag::PX;
        let guarded = flag::PR | flag::PW;
        let rights = |mmu: &Mmu| mmu.entry(va).map(|entry| entry.flags as u8 & 7);
        mmu.page(&mut memory, va, Kind::Read).unwrap();
        assert_eq!(rights(&mmu), Some(normal));
        let (flushes, jumps, space) = (mmu.flushes(), mmu.jump_changes(), mmu.jump_space(true));
        let changes = mmu.changes();
        state.gxf.guarded = true;
        mmu.sync(&state);
        assert_eq!(rights(&mmu), None);
        mmu.page(&mut memory, va, Kind::Read).unwrap();
        assert_eq!(rights(&mmu), Some(guarded));
        assert_eq!(mmu.jump_space(true), space | 1 << 16);
        for _ in 0..3 {
            state.gxf.guarded = false;
            mmu.sync(&state);
            assert_eq!(rights(&mmu), Some(normal));
            assert_eq!(mmu.jump_space(true), space);
            state.gxf.guarded = true;
            mmu.sync(&state);
            assert_eq!(rights(&mmu), Some(guarded));
        }
        // What keeps a translation beside the TLB hears of each change, and
        // the jump cache, which has the tag, does not empty.
        assert_eq!(mmu.changes(), changes + 7);
        assert_eq!((mmu.flushes(), mmu.jump_changes()), (flushes, jumps));
        // Another value of the permission register, without the right to
        // execute, drops the entry, and the jump cache has another tag for it.
        // The entry of the other state waits for the way back.
        state.gxf.perm[crate::gxf::perm::EL1] = 0x2;
        mmu.sync(&state);
        assert_eq!((rights(&mmu), mmu.entries()), (None, 1));
        assert_eq!(mmu.jump_changes(), jumps);
        assert_ne!(mmu.jump_space(true), space | 1 << 16);
        // One that changes with the guarded state in one step does too.
        mmu.page(&mut memory, va, Kind::Read).unwrap();
        state.gxf.perm[crate::gxf::perm::EL1] = 0x9;
        state.gxf.guarded = false;
        mmu.sync(&state);
        assert_eq!((rights(&mmu), mmu.entries()), (None, 0));
        mmu.page(&mut memory, va, Kind::Read).unwrap();
        assert_eq!(rights(&mmu), Some(flag::PX));
    }

    /// A long range takes the entries of each mapping that has a page in it,
    /// also of a block that begins before the range or ends after it.
    #[test]
    fn a_long_range_takes_the_mappings_with_a_page_in_it() {
        // The page 0x2805 of a block of the pages 0x2000 to 0x3fff.
        for (first, count, left) in [
            (0x1000, 0x1000, true),
            (0x1000, 0x1001, false),
            (0x2100, 0x300, false),
            (0x3fff, 0x800, false),
            (0x4000, 0x800, true),
        ] {
            let mut tlb = Tlb::new(TLB_BITS);
            tlb.insert(Entry {
                page: 0x2805,
                phys: 0x4000_0000,
                host: 0,
                watch: 0,
                asid: 7,
                flags: 0,
                span: 25,
                global: false,
            });
            drop_range(&mut tlb, first, count);
            assert_eq!(tlb.len(), usize::from(left), "{first:#x} {count:#x}");
        }
    }

    /// Card #3836: a write of a permission register of SPRR takes from the
    /// fast TLB the pages whose rights changed, also from the entries of the
    /// other guarded state, and leaves the others.
    #[test]
    fn new_rights_drop_the_pages_that_have_them_from_the_fast_tlb() {
        use crate::gxf::perm;
        let va = 0x7f_0000_3000u64;
        // Two pages, of the index 0 and of the index 5.
        let fill = |mmu: &mut Mmu| {
            let fast = mmu.fast_mut().unwrap();
            fast.fill_class(1, false, va, 0x10_0000, 0, 0x4008_0000, 14, false, 0);
            fast.fill_class(
                1,
                false,
                va + 0x4000,
                0x10_4000,
                0,
                0x4008_4000,
                14,
                false,
                5,
            );
        };
        let held = |mmu: &Mmu| {
            let fast = mmu.fast().unwrap();
            [va, va + 0x4000].map(|va| fast.lookup(1, false, va, 8).is_some())
        };
        // The register of EL1: both fields r-x at EL1, and nothing at GL1.
        for (register, value, normal, guarded) in [
            // The field 5 to r-- at EL1, and nothing at GL1.
            (perm::EL1, 0x20_0001u64, [true, false], [true, true]),
            // The field 0 to r-x at EL1 and rw- at GL1.
            (perm::EL1, 0x10_000d, [true, true], [false, true]),
            // Both.
            (perm::EL1, 0, [false, false], [true, true]),
            // A field that neither page has.
            (perm::EL1, 0x10_0301, [true, true], [true, true]),
            // The right of EL0 of the index 5, which both states have.
            (perm::EL0, 0x20_0000, [true, false], [true, false]),
        ] {
            let case = format!("{register} {value:#x}");
            let (_, mut state) = mapped_sprr(va);
            state.gxf.perm[perm::EL1] = 0x10_0001;
            let mut mmu = Mmu::new(&state);
            mmu.set_fast(true);
            fill(&mut mmu);
            state.gxf.guarded = true;
            mmu.sync(&state);
            fill(&mut mmu);
            state.gxf.guarded = false;
            mmu.sync(&state);
            assert_eq!(held(&mmu), [true; 2], "{case}");
            state.gxf.perm[register] = value;
            mmu.sync(&state);
            assert_eq!(held(&mmu), normal, "{case}");
            state.gxf.guarded = true;
            mmu.sync(&state);
            assert_eq!(held(&mmu), guarded, "{case}: the guarded state");
            // Another control too: nothing stays.
            state.gxf.guarded = false;
            mmu.sync(&state);
            state.gxf.perm[register] ^= 0x100;
            state.system.regs[reg::MAIR_EL1] = 0x44;
            mmu.sync(&state);
            assert_eq!(held(&mmu), [false; 2], "{case}");
            state.gxf.guarded = true;
            mmu.sync(&state);
            assert_eq!(held(&mmu), [false; 2], "{case}: the guarded state");
        }
        // A new table base under the same ASID in the same step as a right
        // that neither page has: the pages are not global, and go.
        let (_, mut state) = mapped_sprr(va);
        let mut mmu = Mmu::new(&state);
        mmu.set_fast(true);
        fill(&mut mmu);
        state.gxf.perm[perm::EL1] ^= 0x100;
        state.system.regs[reg::TTBR0_EL1] += 0x1000;
        mmu.sync(&state);
        assert_eq!(held(&mmu), [false; 2]);
    }

    /// Card #3048: a write of a permission register of SPRR drops the TLB,
    /// and the jump cache gets another tag only when a right to execute moves: at
    /// EL0, at the privileged level, or at the guarded one, which may not be the
    /// state of now but whose entries the jump cache holds too. The rights of
    /// before have their tag again when they come back (card #3866).
    #[test]
    fn new_rights_change_the_tag_of_the_jump_cache_when_one_to_execute_moves() {
        use crate::gxf::{config, perm};
        let va = 0x7f_0000_3000u64;
        for guarded in [false, true] {
            // The field of the leaf's index: `EL_RIGHTS` and `GL_RIGHTS`.
            for (register, before, after, moves) in [
                // EL1 r-x to --x, GL1 rw- to r--.
                (perm::EL1, 0xdu64, 0x9u64, false),
                // EL1 r-- to rw-, GL1 none.
                (perm::EL1, 0x2, 0x3, false),
                // EL1 r-x to r--.
                (perm::EL1, 0x1, 0x2, true),
                // EL1 r-- in both, GL1 none to r-x.
                (perm::EL1, 0x2, 0x6, true),
                // EL0 rw- to r--, then r-x to rw-.
                (perm::EL0, 0x3, 0x2, false),
                (perm::EL0, 0x5, 0x3, true),
            ] {
                let (mut memory, mut state) = mapped_sprr(va);
                state.gxf.guarded = guarded;
                state.gxf.perm[register] = before;
                let mut mmu = Mmu::new(&state);
                let was = mmu.page(&mut memory, va, Kind::Read).unwrap();
                let (changes, jumps) = (mmu.changes(), mmu.jump_changes());
                let tags = |mmu: &Mmu| [mmu.jump_space(false), mmu.jump_space(true)];
                let before_tags = tags(&mmu);
                state.gxf.perm[register] = after;
                mmu.sync(&state);
                let case = format!("{register} {before:#x} {after:#x} guarded {guarded}");
                // An entry whose rights are the same stays.
                let is = Mmu::new(&state).page(&mut memory, va, Kind::Read);
                let same = is.unwrap().flags == was.flags;
                assert_eq!(mmu.entries(), usize::from(same), "{case}");
                assert_eq!(mmu.changes(), changes + 1, "{case}");
                assert_eq!(mmu.jump_changes(), jumps, "{case}");
                let differ = std::iter::zip(tags(&mmu), before_tags).map(|(is, was)| is != was);
                assert_eq!(differ.collect::<Vec<_>>(), [moves; 2], "{case}");
                state.gxf.perm[register] = before;
                mmu.sync(&state);
                assert_eq!(tags(&mmu), before_tags, "{case}");
            }
        }
        // SPRR off: the rights come from the fixed function.
        let (_, mut state) = mapped_sprr(va);
        let mut mmu = Mmu::new(&state);
        let jumps = mmu.jump_changes();
        state.gxf.sprr_config &= !config::EN;
        mmu.sync(&state);
        assert_eq!(mmu.jump_changes(), jumps + 1);
    }

    /// Card #3866: more rights to execute than the jump cache keeps. Those that
    /// went have another tag when they come back, and an ASID has the tags of
    /// those that are kept, and no other.
    #[test]
    fn rights_that_lost_their_place_get_a_new_tag() {
        let (_, mut state) = mapped_sprr(0x7f_0000_3000);
        let mut mmu = Mmu::new(&state);
        // The fields of two indexes, each with the right or without it.
        let mut tag = |mmu: &mut Mmu, n: u64| {
            let fields = (0..4).map(|bit| (n >> bit & 1) << (4 * bit));
            state.gxf.perm[crate::gxf::perm::EL1] = fields.sum();
            mmu.sync(&state);
            mmu.jump_space(true)
        };
        let first: Vec<u64> = (0..JUMP_RIGHTS as u64).map(|n| tag(&mut mmu, n)).collect();
        for (n, was) in first.iter().enumerate() {
            assert_eq!(tag(&mut mmu, n as u64), *was);
        }
        assert_eq!(tag(&mut mmu, 0), first[0]);
        // One more: 1 was used the longest ago.
        let new = tag(&mut mmu, 8);
        assert!(!first.contains(&new));
        assert_eq!(tag(&mut mmu, 0), first[0]);
        let asid = mmu.asid();
        let kept: Vec<u64> = mmu.jump_spaces_of(asid).collect();
        assert_eq!(kept.len(), 2 * JUMP_RIGHTS);
        for (n, was) in first.iter().enumerate() {
            assert_eq!(kept.contains(was), n != 1, "{n}");
            assert_eq!(kept.contains(&(was | SPACE_GUARDED)), n != 1, "{n}");
        }
        assert!(kept.contains(&new));
        // Each that comes now is one that went before.
        let mut seen: Vec<u64> = first.iter().copied().chain([new]).collect();
        for n in (1..=9).cycle().take(40) {
            let again = tag(&mut mmu, n);
            assert!(!seen.contains(&again), "{n}");
            seen.push(again);
        }
    }

    /// Card #3866: code of the privileged level has one tag for every ASID until
    /// it runs from a page that is not global, and has it again when the jump
    /// cache was emptied. Code of EL0 always has the ASID.
    #[test]
    fn a_kernel_page_that_is_not_global_ends_the_tag_of_every_asid() {
        let (_, mut state) = mapped_sprr(0x7f_0000_3000);
        let mut mmu = Mmu::new(&state);
        let mut tags = |mmu: &mut Mmu, asid: u64| {
            let base = state.system.regs[reg::TTBR0_EL1] & ((1 << 48) - 1);
            state.system.regs[reg::TTBR0_EL1] = base | asid << 48;
            mmu.sync(&state);
            [mmu.jump_space(false), mmu.jump_space(true)]
        };
        let [one, two] = [1, 2].map(|asid| tags(&mut mmu, asid));
        assert!(one[0] == two[0] && one[1] != two[1]);
        assert!(one[0] != one[1] && two[0] != two[1]);
        let changes = (mmu.changes(), mmu.jump_changes());
        for (user, global) in [(true, true), (true, false), (false, true)] {
            assert!(mmu.note_code(user, global));
        }
        assert_eq!((mmu.changes(), mmu.jump_changes()), changes);
        assert!(!mmu.note_code(false, false));
        assert_eq!(
            (mmu.changes(), mmu.jump_changes()),
            (changes.0 + 1, changes.1)
        );
        assert!(mmu.note_code(false, false));
        for (asid, was) in [(1, one), (2, two)] {
            assert_eq!(tags(&mut mmu, asid), [was[1]; 2]);
            assert!(mmu.jump_spaces_of(asid as u16).any(|space| space == was[1]));
        }
        mmu.forget_jumps();
        assert_eq!(tags(&mut mmu, 1), one);
    }

    /// Card #3866: no entry of the jump cache is made for code of the privileged
    /// level when nothing says that its page is global, and none under the tag
    /// of every ASID for the first page that is not.
    #[test]
    fn the_span_of_kernel_code_is_given_only_when_its_page_is_known() {
        let va = 0x7f_0000_3000u64;
        let (mut memory, state) = mapped_sprr(va);
        let mut mmu = Mmu::new(&state);
        assert_eq!(mmu.fetch_span(va, false), None);
        assert_eq!(
            mmu.fetch_span(va, true),
            Some(vmlab_hv_tcg_jit::SPAN_UNKNOWN)
        );
        mmu.page(&mut memory, va, Kind::Read).unwrap();
        let entry = mmu.entry(va).unwrap();
        assert!(!entry.global);
        assert_eq!(mmu.fetch_span(va, true), Some(entry.span));
        assert_eq!(mmu.fetch_span(va, false), None);
        // The tag has the ASID from now on.
        assert_eq!(mmu.fetch_span(va, false), Some(entry.span));
        assert_eq!(
            mmu.fetch_span(va + 0x1_0000, false),
            Some(vmlab_hv_tcg_jit::SPAN_UNKNOWN)
        );
    }

    /// MR5 (card #2916): every invalidation reaches the entries of the
    /// guarded state that does not run, in the TLB and in the fast TLB.
    #[test]
    fn an_invalidation_reaches_the_entries_of_both_guarded_states() {
        type Drop = fn(&mut Mmu, &mut State);
        /// A range of 2,048 pages of 4K: TG 1, SCALE 2, NUM 0.
        const LONG: u64 = 1 << 46 | 2 << 44;
        let va = 0x7f_0000_3000u64;
        // What drops the entry of the TLB, and those of the fast TLB for
        // reads and for writes.
        let cases: [(&str, Drop, [bool; 3]); 11] = [
            ("nothing", |_, _| (), [false; 3]),
            ("all", |mmu, _| mmu.flush(), [true; 3]),
            ("regime", |mmu, _| mmu.flush_regime(Regime::El10), [true; 3]),
            (
                "page",
                |mmu, _| mmu.flush_page(Regime::El10, 0x7f_0000_3000 >> 12, Some(7)),
                [true; 3],
            ),
            (
                "a long range",
                |mmu, _| mmu.flush_range(Regime::El10, LONG | 0x7f_0000_0000 >> 12, Some(7)),
                [true; 3],
            ),
            (
                "a long range after the page",
                |mmu, _| mmu.flush_range(Regime::El10, LONG | 0x7f_0001_0000 >> 12, Some(7)),
                [false; 3],
            ),
            ("asid", |mmu, _| mmu.flush_asid(Regime::El10, 7), [true; 3]),
            (
                "another asid",
                |mmu, _| mmu.flush_asid(Regime::El10, 8),
                [false; 3],
            ),
            (
                "a page of code",
                |mmu, _| mmu.drop_writes(0x4008_0000),
                [false, false, true],
            ),
            (
                "another base under the same ASID",
                |mmu, state| {
                    state.system.regs[reg::TTBR0_EL1] += 0x1000;
                    mmu.sync(state);
                },
                [false, true, true],
            ),
            (
                "PAN set",
                |mmu, state| {
                    state.pan = true;
                    mmu.sync(state);
                },
                [false, true, true],
            ),
        ];
        for (name, drop, [tlb, reads, writes]) in cases {
            let (mut memory, mut state) = mapped_sprr(va);
            let mut mmu = Mmu::new(&state);
            mmu.set_fast(true);
            let fill = |mmu: &mut Mmu, memory: &mut FlatMemory| {
                mmu.page(memory, va, Kind::Read).unwrap();
                let fast = mmu.fast_mut().unwrap();
                fast.fill(1, false, va, 0x10_0000, 0, 0x4008_0000, 12, false);
                fast.fill(1, true, va, 0x10_0000, 0x77, 0x4008_0000, 12, false);
                // As privileged accesses of a page of EL0 with PAN clear.
                mmu.note_fill(flag::UR, false, va);
                mmu.note_fill(flag::UR, true, va);
            };
            let held = |mmu: &Mmu| {
                let fast = mmu.fast().unwrap();
                [
                    mmu.entry(va).is_some(),
                    fast.lookup(1, false, va, 8).is_some(),
                    fast.lookup(1, true, va, 8).is_some(),
                ]
            };
            fill(&mut mmu, &mut memory);
            state.gxf.guarded = true;
            mmu.sync(&state);
            assert_eq!(held(&mmu), [false; 3], "{name}");
            fill(&mut mmu, &mut memory);
            drop(&mut mmu, &mut state);
            let left = [!tlb, !reads, !writes];
            assert_eq!(held(&mmu), left, "{name}: the state that runs");
            state.gxf.guarded = false;
            mmu.sync(&state);
            assert_eq!(held(&mmu), left, "{name}: the other state");
        }
    }

    /// Card #2980: a change of PAN to set drops the EL1 entries of pages of
    /// EL0 from the fast TLB, and those of the kernel's own pages stay.
    #[test]
    fn a_change_of_pan_keeps_the_entries_of_the_kernels_pages() {
        let (user, kernel) = (0x7f_0000_3000u64, 0xffff_0000_0010_0000u64);
        let (_, mut state, _) = mapped(user, 0x4008_0000 | TABLE | AF | NOT_GLOBAL);
        let mut mmu = Mmu::new(&state);
        mmu.set_fast(true);
        for round in 1..=2 {
            state.pan = false;
            mmu.sync(&state);
            for (va, flags) in [(user, flag::UR | flag::PR), (kernel, flag::PR)] {
                let fast = mmu.fast_mut().unwrap();
                fast.fill(1, false, va, 0x10_0000, 0, 0x4008_0000, 12, false);
                mmu.note_fill(flags, false, va);
            }
            state.pan = true;
            mmu.sync(&state);
            let fast = mmu.fast().unwrap();
            assert!(fast.lookup(1, false, user, 8).is_none());
            assert!(fast.lookup(1, false, kernel, 8).is_some());
            assert_eq!(mmu.pan_counts().1, round);
        }
        // With nothing of EL0 filled, a change drops nothing.
        for pan in [false, true] {
            state.pan = pan;
            mmu.sync(&state);
        }
        assert_eq!(mmu.pan_counts().1, 2);
    }

    /// Card V6: the fast TLB keeps a set of entries for each ASID used last,
    /// and a TLBI by ASID drops from it only what that ASID names.
    #[test]
    fn the_fast_tlb_keeps_the_entries_of_each_asid_used_last() {
        let va = 0x7f_0000_3000u64;
        let kernel = 0xffff_0000_0010_0000u64;
        let (_, mut state, _) = mapped(va, 0x4008_0000 | TABLE | AF | NOT_GLOBAL);
        let mut mmu = Mmu::new(&state);
        mmu.set_fast(true);
        let ttbr0 = state.system.regs[reg::TTBR0_EL1] & 0xffff_ffff_ffff;
        let fill = |mmu: &mut Mmu| {
            let fast = mmu.fast_mut().unwrap();
            fast.fill(0, false, va, 0x10_0000, 0, 0x4008_0000, 12, false);
            fast.fill(1, true, va, 0x10_0000, 0x77, 0x4008_0000, 12, false);
            fast.fill(1, false, kernel, 0x20_0000, 0, 0x4010_0000, 12, true);
        };
        let held = |mmu: &Mmu| {
            let fast = mmu.fast().unwrap();
            (
                fast.lookup(0, false, va, 8).is_some(),
                fast.lookup(1, true, va, 8).is_some(),
                fast.lookup(1, false, kernel, 8).is_some(),
            )
        };
        let mut switch = |mmu: &mut Mmu, base: u64, asid: u64| {
            state.system.regs[reg::TTBR0_EL1] = base | asid << 48;
            mmu.sync(&state);
        };
        fill(&mut mmu);
        // A process switch, and back: the entries of ASID 7 wait in their
        // set.
        switch(&mut mmu, ttbr0 + 0x1000, 8);
        assert_eq!(held(&mmu), (false, false, false));
        switch(&mut mmu, ttbr0, 7);
        assert_eq!(held(&mmu), (true, true, true));
        // A new base under the same ASID drops what is not global.
        switch(&mut mmu, ttbr0 + 0x2000, 7);
        assert_eq!(held(&mmu), (false, false, true));
        // A TLBI of another ASID drops nothing of this one, one of this
        // ASID (eight bits of it) what is not global, also from its set
        // while another ASID runs.
        fill(&mut mmu);
        mmu.flush_asid(Regime::El10, 8);
        assert_eq!(held(&mmu), (true, true, true));
        switch(&mut mmu, ttbr0, 8);
        mmu.flush_asid(Regime::El10, 0x107);
        switch(&mut mmu, ttbr0 + 0x2000, 7);
        assert_eq!(held(&mmu), (false, false, true));
        // A TLBI of the page of a global entry drops it in every set.
        switch(&mut mmu, ttbr0, 8);
        mmu.flush_page(Regime::El10, kernel >> 12 & TLBI_PAGE_BITS, None);
        switch(&mut mmu, ttbr0 + 0x2000, 7);
        assert_eq!(held(&mmu), (false, false, false));
        // A change of a control register drops everything of every set.
        fill(&mut mmu);
        switch(&mut mmu, ttbr0, 8);
        fill(&mut mmu);
        state.system.regs[reg::MAIR_EL1] = 0x44;
        mmu.sync(&state);
        assert!(mmu.fast().unwrap().is_empty());
    }

    #[test]
    fn an_invalidation_by_address_drops_every_page_of_a_block() {
        let va = 0x7f_0020_0000u64;
        let (mut memory, state, path) = mapped(va, 0);
        // A block of 2 MiB at level 2, in place of the table of level 3.
        memory
            .write(path[2], &(0x4000_0000u64 | VALID | AF).to_le_bytes())
            .unwrap();
        let mut mmu = Mmu::new(&state);
        for page in [0u64, 5, 0x1ff] {
            let (phys, _) = mmu
                .translate(&mut memory, va + page * 0x1000, Kind::Read, false)
                .unwrap();
            assert_eq!(phys, 0x4000_0000 + page * 0x1000);
        }
        assert_eq!(mmu.entries(), 3);
        let (descriptors, phys) = mmu.trace(&mut memory, va + 0x5123);
        assert_eq!((descriptors.len(), phys), (3, Some(0x4000_5123)));
        // The address of the TLBI is in the middle of the block.
        mmu.flush_page(Regime::El10, (va + 0x10_0000) >> 12, None);
        assert_eq!(mmu.entries(), 0);
    }
}
