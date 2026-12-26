//! Exceptions and exception levels (DESIGN.md G4): what is taken to EL1, the
//! syndrome that it leaves, the entry, the return, and the interrupt masks.
//! EL0 and EL1 exist. The level is data: every entry asks `target_el`, the
//! banks have room for EL2, and nothing here assumes that EL1 is the highest
//! level. EL3 is never built.
//!
//! Sources read (DESIGN.md "Sources"):
//! - S6: the registers of a running QEMU after each exception and each
//!   return, through the lockstep of this card (`VERIFICATION.md`, card C6):
//!   ESR_EL1, FAR_EL1, ELR_EL1, SPSR_EL1, the PC and CPSR are compared after
//!   every instruction.
//! - No file of S2 to S5 was opened, and no text of the Arm manual. The
//!   layout of a syndrome and of the vector table is general knowledge of
//!   the architecture. QEMU's source was not read (X1).

use crate::state::State;
use crate::sysreg::{self, Extensions, reg, sctlr};

/// A synchronous exception.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exception {
    /// The Undefined Instruction exception: an encoding or a register that
    /// this CPU does not have, or an access that this level may not make.
    Undefined,
    /// `WFI` or `WFE` at EL0 while SCTLR_EL1 traps it. `true`: `WFE`.
    WaitTrap(bool),
    /// An FP or AdvSIMD instruction while CPACR_EL1.FPEN disables them.
    FpAccess,
    /// An instruction while PSTATE.IL is set.
    IllegalState,
    /// `SVC` with its immediate.
    SupervisorCall(u16),
    /// A system instruction that a control bit traps to EL1, with its ISS.
    SystemTrap(u32),
    /// No instruction can be fetched at the PC, with the fault status code
    /// of `mmu::Fault::status`.
    InstructionAbort(u8),
    /// A load, a store or a cache operation by address that cannot be made
    /// (card C8).
    DataAbort {
        /// The fault status code of `mmu::Fault::status`.
        status: u8,
        /// The access writes.
        write: bool,
        /// The access is a cache maintenance or an address translation
        /// instruction.
        cache: bool,
        /// The address, for FAR_EL1.
        address: u64,
    },
    /// The PC is not a multiple of four.
    PcAlignment,
    /// `BRK` with its immediate.
    Breakpoint(u16),
    /// `HVC` with its immediate, on a model with EL2 (E5 of phase asahi):
    /// an exception to EL2, not a call of the machine.
    HypervisorCall(u16),
    /// A failed check of pointer authentication on a CPU with FEAT_FPAC
    /// (card Y13): class 0x1C, the ISS bit 1 for a data key, bit 0 for key
    /// B.
    PointerAuth(u8),
    /// The Branch Target exception (BTI, N16 of phase-aarch64-v8x): the
    /// first instruction after an indirect branch is in a guarded page
    /// and is not compatible with PSTATE.BTYPE, which the syndrome holds.
    BranchTarget(u8),
    /// A fault of stage 2 (E9 of phase asahi): an instruction fetch, or a
    /// load, a store or a cache operation, of EL1 or EL0 that stage 2 does
    /// not translate. EL2 takes it, with the IPA in HPFAR_EL2.
    Stage2Abort {
        /// The fault status code of `mmu::Fault::status`.
        status: u8,
        /// An instruction fetch (class 0x20), else a data access (0x24).
        instruction: bool,
        write: bool,
        cache: bool,
        /// The fault came from a descriptor of stage 1.
        s1ptw: bool,
        /// The virtual address, for FAR_EL2.
        address: u64,
        ipa: u64,
        /// The ISS bits 24 to 14 of a data access that the syndrome
        /// describes (ISV and the access): `exec::access_syndrome`.
        access: u32,
    },
    /// A system instruction (class 0x18), `WFI` or `WFE` (class 0x01, `true`
    /// for `WFE`), or `SMC` (class 0x17, with its immediate) of EL1 or EL0
    /// that a bit of EL2 traps there (E9 of phase asahi).
    SystemTrapEl2(u32),
    WaitTrapEl2(bool),
    SmcTrap(u16),
    /// The exception of AMX (class 0x3F, card #2974): an instruction that
    /// `amx::check` refuses, with the ISS of `amx::iss`. `el2`: the control
    /// register of EL2 refuses it to a guest, and EL2 takes it.
    AppleAmx {
        iss: u8,
        el2: bool,
    },
}

impl Exception {
    /// The exception of the fault `fault` of an access, made at the
    /// virtual address `address`: an abort of stage 1, or of stage 2 (E9 of
    /// phase asahi). `access`: the ISS bits of the access for a fault of
    /// stage 2 (`Stage2Abort::access`), which the loop fills in later where
    /// it is 0.
    pub fn of_data_fault(fault: crate::mmu::Fault, write: bool, cache: bool, address: u64) -> Self {
        match fault.stage2 {
            Some(stage2) => Self::Stage2Abort {
                status: fault.status(),
                instruction: false,
                write,
                cache,
                s1ptw: stage2.s1ptw,
                address,
                ipa: stage2.ipa,
                access: 0,
            },
            None => Self::DataAbort {
                status: fault.status(),
                write,
                cache,
                address,
            },
        }
    }

    /// The exception of the fault `fault` of the fetch of the instruction
    /// at `pc`.
    pub fn of_fetch_fault(fault: crate::mmu::Fault, pc: u64) -> Self {
        match fault.stage2 {
            Some(stage2) => Self::Stage2Abort {
                status: fault.status(),
                instruction: true,
                write: false,
                cache: false,
                s1ptw: stage2.s1ptw,
                address: pc,
                ipa: stage2.ipa,
                access: 0,
            },
            None => Self::InstructionAbort(fault.status()),
        }
    }
}

/// The fault status code of an address that is wider than the physical
/// addresses of the CPU, at level 0. With the MMU off QEMU reports it for a
/// PC above its 40 bits (the lockstep of card C6, ESR_EL1 0x86000000).
pub const ADDRESS_SIZE: u8 = 0x00;
/// The fault status code of a synchronous external abort: the memory of the
/// machine holds nothing at the address.
pub const EXTERNAL: u8 = 0x10;

/// The instruction length bit of a syndrome: every A64 instruction is 32
/// bits long.
const IL: u32 = 1 << 25;

impl Exception {
    /// ESR_EL1 for the exception, taken from the level `from` to EL1.
    pub fn syndrome(self, from: u8) -> u32 {
        self.syndrome_to(from, 1)
    }

    /// The syndrome of the exception taken from the level `from` to the
    /// level `target`: an abort says whether it came from a lower level.
    pub fn syndrome_to(self, from: u8, target: u8) -> u32 {
        let lower = u32::from(from < target);
        let (class, iss) = match self {
            Self::Undefined => (0x00, 0),
            // CV and COND say "always", and bit 0 says which instruction.
            Self::WaitTrap(wfe) => (0x01, 0x01e0_0000 | u32::from(wfe)),
            Self::FpAccess => (0x07, 0x01e0_0000),
            Self::IllegalState => (0x0e, 0),
            Self::SupervisorCall(immediate) => (0x15, u32::from(immediate)),
            Self::SystemTrap(iss) => (0x18, iss),
            // 0x20 from a lower level, 0x21 from the same one.
            Self::InstructionAbort(status) => (0x21 - lower, u32::from(status)),
            // 0x24 from a lower level, 0x25 from the same one. No valid
            // instruction syndrome: QEMU gives none for a fault of stage 1.
            Self::DataAbort {
                status,
                write,
                cache,
                ..
            } => (
                0x25 - lower,
                u32::from(cache) << 8 | u32::from(write) << 6 | u32::from(status),
            ),
            Self::PcAlignment => (0x22, 0),
            Self::Breakpoint(immediate) => (0x3c, u32::from(immediate)),
            Self::HypervisorCall(immediate) => (0x16, u32::from(immediate)),
            Self::PointerAuth(iss) => (0x1c, u32::from(iss)),
            Self::BranchTarget(btype) => (0x0d, u32::from(btype & 3)),
            // Always from a lower level: EL2 takes it from EL1 or EL0.
            Self::Stage2Abort {
                status,
                instruction: true,
                s1ptw,
                ..
            } => (0x20, u32::from(s1ptw) << 7 | u32::from(status)),
            Self::Stage2Abort {
                status,
                write,
                cache,
                s1ptw,
                access,
                ..
            } => (
                0x24,
                access << 14
                    | u32::from(cache) << 8
                    | u32::from(s1ptw) << 7
                    | u32::from(write) << 6
                    | u32::from(status),
            ),
            Self::SystemTrapEl2(iss) => (0x18, iss),
            Self::WaitTrapEl2(wfe) => (0x01, 0x01e0_0000 | u32::from(wfe)),
            Self::SmcTrap(immediate) => (0x17, u32::from(immediate)),
            Self::AppleAmx { iss, .. } => (0x3f, u32::from(iss)),
        };
        class << 26 | IL | iss
    }

    /// What the exception at `pc` writes to FAR_EL1, when it writes it.
    pub(crate) fn far(self, pc: u64) -> Option<u64> {
        match self {
            Self::InstructionAbort(_) | Self::PcAlignment => Some(pc),
            Self::DataAbort { address, .. } | Self::Stage2Abort { address, .. } => Some(address),
            _ => None,
        }
    }

    /// The address that ELR_EL1 gets for an exception at `pc`: the next
    /// instruction after a call, the instruction itself after a fault.
    pub fn return_address(self, pc: u64) -> u64 {
        match self {
            Self::SupervisorCall(_) | Self::HypervisorCall(_) => pc.wrapping_add(4),
            _ => pc,
        }
    }
}

/// An asynchronous exception: one of the two interrupt lines of the core.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interrupt {
    Irq,
    Fiq,
    /// A virtual IRQ or FIQ (E9 of phase asahi): HCR_EL2.VI or VF while
    /// IMO or FMO is set, which EL1 takes from EL1 and EL0.
    VirtualIrq,
    VirtualFiq,
    /// A physical SError that the machine raised (`State::serror`, phase
    /// asahi N29, card Z22): masked by PSTATE.A, routed to EL2 by
    /// HCR_EL2.AMO or TGE.
    SError,
}

/// The syndrome of an SError (class 0x2F, IL set): IDS set with an
/// IMPLEMENTATION DEFINED syndrome of 0. Ours (phase asahi N29, mark D): no
/// open text that card Z22 read gives the syndrome of the M1's SError.
pub const SERROR_SYNDROME: u64 = 0x2f << 26 | 1 << 25 | 1 << 24;

/// What an entry is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    Exception(Exception),
    Interrupt(Interrupt),
}

/// The level that takes an exception or an interrupt from this state. With
/// EL0 and EL1 that is EL1 always. On a model with EL2 (E5 of phase asahi)
/// EL2 takes what comes from EL2, from EL0 while HCR_EL2.TGE is set, an
/// `HVC`, an FP access that CPTR_EL2 traps and CPACR_EL1 does not, and the
/// interrupts that HCR_EL2 routes there. An interrupt that goes to a lower
/// level than the current one is not taken (`pending`).
pub fn target_el(cause: Cause, state: &State) -> u8 {
    if !state.has_el2() {
        return 1;
    }
    let el = state.context.el;
    let hcr = state.system.regs[reg::HCR_EL2];
    let tge = hcr & sysreg::HCR_TGE != 0;
    match cause {
        Cause::Interrupt(Interrupt::Irq) if tge || hcr & sysreg::HCR_IMO != 0 => 2,
        Cause::Interrupt(Interrupt::Fiq) if tge || hcr & sysreg::HCR_FMO != 0 => 2,
        Cause::Interrupt(Interrupt::SError) if tge || hcr & sysreg::HCR_AMO != 0 => 2,
        Cause::Interrupt(_) => 1,
        _ if el == 2 || state.host() => 2,
        Cause::Exception(
            Exception::HypervisorCall(_)
            | Exception::Stage2Abort { .. }
            | Exception::SystemTrapEl2(_)
            | Exception::WaitTrapEl2(_)
            | Exception::SmcTrap(_)
            | Exception::AppleAmx { el2: true, .. },
        ) => 2,
        Cause::Exception(Exception::FpAccess) => {
            let fpen = (state.system.regs[reg::CPACR_EL1] >> 20) & 3;
            let el1_allows = fpen == 3 || (fpen == 1 && el != 0);
            if el1_allows { 2 } else { 1 }
        }
        Cause::Exception(_) => 1,
    }
}

/// Whether CPTR_EL2 traps an FP access of the current level to EL2 while
/// the level runs in the regime of EL1 (E5 of phase asahi): FPEN has its
/// bit 0 clear, in the layout with E2H set.
pub fn cptr_traps_fp(state: &State) -> bool {
    state.has_el2() && !state.host() && (state.system.regs[reg::CPTR_EL2] >> 20) & 1 == 0
}

/// The offset of a vector in the table: the kind of entry in the bits 8 and
/// 7, and where it comes from in the bits 10 and 9.
pub fn vector_offset(cause: Cause, from: u8, target: u8, sp_sel: bool) -> u64 {
    let kind = match cause {
        Cause::Exception(_) => 0x000,
        Cause::Interrupt(Interrupt::Irq | Interrupt::VirtualIrq) => 0x080,
        Cause::Interrupt(Interrupt::Fiq | Interrupt::VirtualFiq) => 0x100,
        Cause::Interrupt(Interrupt::SError) => 0x180,
    };
    let source = if from < target {
        0x400
    } else if sp_sel {
        0x200
    } else {
        0x000
    };
    source + kind
}

/// The registers that an exception taken to `target` writes: SPSR, ELR,
/// ESR, FAR and VBAR of that level.
fn bank(target: u8) -> [usize; 5] {
    if target == 2 {
        [
            reg::SPSR_EL2,
            reg::ELR_EL2,
            reg::ESR_EL2,
            reg::FAR_EL2,
            reg::VBAR_EL2,
        ]
    } else {
        [
            reg::SPSR_EL1,
            reg::ELR_EL1,
            reg::ESR_EL1,
            reg::FAR_EL1,
            reg::VBAR_EL1,
        ]
    }
}

/// Take `cause` at the instruction `pc`: the registers of the target level
/// get the state, and the CPU goes on at the vector. For an interrupt `pc`
/// is the instruction that has not run.
pub fn enter(state: &mut State, cause: Cause, pc: u64) {
    let target = target_el(cause, state);
    // GXF (phase asahi N22, card Z18): from a guarded level to itself the
    // entry goes through the guarded bank. To a higher level it leaves the
    // guarded state first.
    let guarded = crate::gxf::entry_bank(state, target);
    let from = state.context.el;
    let offset = vector_offset(cause, from, target, state.context.sp_sel);
    // PSTATE.BTYPE as it was before the instruction that takes the
    // exception (N16): the loop holds it aside while that instruction runs
    // (`State::btype_held`). A call saves it too, though it returns after
    // itself, as QEMU's `max` does (the lockstep of card Y14).
    let saved = u64::from(state.cpsr()) | u64::from(state.btype_held & 3) << 10;
    state.btype = 0;
    state.btype_held = 0;
    let tge = state.system.regs[reg::HCR_EL2] & sysreg::HCR_TGE != 0;
    let vector = if let Some(level) = guarded {
        let bank = &mut state.gxf.banks[level];
        bank.spsr = saved;
        bank.aspsr = 1;
        match cause {
            Cause::Exception(exception) => {
                bank.elr = exception.return_address(pc);
                bank.esr = u64::from(exception.syndrome_to(from, target));
                if let Some(address) = exception.far(pc) {
                    bank.far = address;
                }
            }
            Cause::Interrupt(interrupt) => {
                bank.elr = pc;
                if interrupt == Interrupt::SError {
                    bank.esr = SERROR_SYNDROME;
                }
            }
        }
        bank.vbar.wrapping_add(offset)
    } else {
        let [spsr, elr, esr, far, vbar] = bank(target);
        let system = &mut state.system;
        system.regs[spsr] = saved;
        match cause {
            Cause::Exception(exception) => {
                system.regs[elr] = exception.return_address(pc);
                system.regs[esr] = u64::from(exception.syndrome_to(from, target));
                if let Some(address) = exception.far(pc) {
                    system.regs[far] = address;
                }
            }
            Cause::Interrupt(interrupt) => {
                system.regs[elr] = pc;
                if interrupt == Interrupt::SError {
                    system.regs[esr] = SERROR_SYNDROME;
                }
            }
        }
        system.regs[vbar].wrapping_add(offset)
    };
    if cause == Cause::Interrupt(Interrupt::SError) {
        state.serror = false;
    }
    // HPFAR_EL2.FIPA: the bits 47 to 12 of the IPA in 43 to 4 (E9 of phase
    // asahi).
    if let Cause::Exception(Exception::Stage2Abort { ipa, .. }) = cause {
        state.system.regs[reg::HPFAR_EL2] = (ipa >> 12) << 4 & 0x0000_0fff_ffff_fff0;
    }
    let system = &mut state.system;
    // The SCTLR of the level that takes it: SPAN and DSSBS.
    let sctlr = system.regs[if target == 2 {
        reg::SCTLR_EL2
    } else {
        reg::SCTLR_EL1
    }];
    // QEMU clears N, Z, C and V at an entry (the lockstep of card C6 found
    // it at the first exception). The saved PSTATE has them, so a guest
    // sees it only in a handler that reads the flags before it sets them.
    // QEMU is the reference (DESIGN.md P2, U1).
    state.set_nzcv(0);
    state.daif = 0xf;
    state.il = false;
    state.pstate13 = false;
    // PAN (N1): set unless SCTLR.SPAN of the target says to keep it, at an
    // entry to EL1, and at one to EL2 while TGE is set, when the regime
    // EL2&0 has the pages of EL0 (E5 of phase asahi). UAO (N6): clear.
    if state.system.model.extensions.contains(Extensions::PAN)
        && (target == 1 || tge)
        && sctlr & sctlr::SPAN == 0
    {
        state.pan = true;
    }
    state.uao = false;
    // DIT clears, as the leader `max` clears it (the lockstep of card Y3
    // of phase-aarch64-v8x, group system). SSBS takes SCTLR.DSSBS of the
    // target (N13).
    state.dit = false;
    if sysreg::SSBS.holds(&state.system) {
        state.ssbs = sctlr & sctlr::DSSBS != 0;
    }
    state.context.el = target;
    state.context.sp_sel = true;
    state.refresh();
    state.set_pc(vector);
}

/// Whether a saved PSTATE names a state that EL1 can return to: EL0 with
/// SP_EL0, or EL1 with either stack pointer, in AArch64.
pub fn return_is_legal(spsr: u64, from: u8) -> bool {
    let aarch32 = spsr & 0x10 != 0;
    let level = (spsr >> 2) as u8 & 3;
    let reserved = spsr & 2 != 0;
    let sp_sel = spsr & 1 != 0;
    !aarch32 && !reserved && level <= from && !(level == 0 && sp_sel)
}

/// Whether the current level of `state` can return to a saved PSTATE: as
/// `return_is_legal`, and never to EL1 while HCR_EL2.TGE is set (E5 of
/// phase asahi).
pub fn legal_return(spsr: u64, state: &State) -> bool {
    let level = (spsr >> 2) as u8 & 3;
    let tge = state.has_el2() && state.system.regs[reg::HCR_EL2] & sysreg::HCR_TGE != 0;
    return_is_legal(spsr, state.context.el) && !(level == 1 && tge)
}

/// `ERET` at EL1 or EL2: PSTATE comes from the SPSR of the level and the PC
/// from its ELR. A saved state that the level cannot return to sets
/// PSTATE.IL and leaves the level and the stack pointer as they are.
pub fn exception_return(state: &mut State) {
    let target = return_address(state);
    exception_return_to(state, target);
}

/// The address that an exception return goes to: ELR of the current
/// level, or, while the level runs guarded, ELR of its guarded bank
/// (`gxf::return_bank`).
pub fn return_address(state: &State) -> u64 {
    match crate::gxf::return_bank(state) {
        Some(bank) => bank.elr,
        None => state.system.regs[elr_row(state)],
    }
}

/// The ELR of the current level.
pub fn elr_row(state: &State) -> usize {
    if state.context.el == 2 {
        reg::ELR_EL2
    } else {
        reg::ELR_EL1
    }
}

/// An exception return to `target` in place of ELR: `ERETAA` and `ERETAB`
/// return to ELR checked (card Y13). The saved PSTATE is SPSR of the
/// current level, or, while the level runs guarded, SPSR of its guarded
/// bank; the guarded state stays as it is.
pub fn exception_return_to(state: &mut State, target: u64) {
    let spsr = match crate::gxf::return_bank(state) {
        Some(bank) => bank.spsr,
        None => {
            state.system.regs[if state.context.el == 2 {
                reg::SPSR_EL2
            } else {
                reg::SPSR_EL1
            }]
        }
    };
    state.set_nzcv((spsr >> 28) as u8 & 15);
    state.daif = (spsr >> 6) as u8 & 15;
    if legal_return(spsr, state) {
        // PAN and UAO (N1, N6) come back with a legal return only: after
        // one to a state that does not exist QEMU's `max` keeps both (the
        // lockstep of card Y6 found UAO kept).
        state.set_pan_uao(spsr as u32);
        // A return to an illegal state leaves DIT and SSBS as they are, as
        // the leaders do (the lockstep of card Y3, group system).
        state.take_dit_ssbs(spsr);
        // BTYPE (N16) comes back with the rest of PSTATE, unless the
        // `ERET` is itself the first instruction after an indirect branch
        // or a return (BTYPE held, in a page that is not guarded): then it
        // is 0, as on QEMU's `max` (the lockstep of card Y14, group system).
        state.take_btype(spsr);
        if state.btype_held != 0 {
            state.btype = 0;
        }
        state.context.el = (spsr >> 2) as u8 & 3;
        state.context.sp_sel = spsr & 1 != 0;
        state.il = spsr & (1 << 20) != 0;
        state.pstate13 = false;
    } else {
        state.il = true;
        state.pstate13 = spsr & (1 << 13) != 0;
        state.btype = 0;
    }
    state.refresh();
    // With tagged addresses the PC does not keep the tag.
    state.set_pc(state.untagged(target));
}

/// The interrupt that the CPU takes now, when a line is high and PSTATE
/// does not mask it. A pending SError goes first (card Z22, ours), then
/// FIQ. On a model with EL2 an interrupt that goes to a higher level than
/// the current one is not masked by PSTATE, and one that goes to a lower
/// level is not taken (E5 of phase asahi). With HCR_EL2.E2H and TGE both
/// set, PSTATE masks an interrupt at EL0 too, as QEMU's
/// `arm_excp_unmasked` has it from the Arm manual (G1456 of phase
/// macos-m1: the trusted execution monitor runs at EL0 with all masked,
/// and the page table monitor refuses an interrupt from there).
pub fn pending(state: &State, irq: bool, fiq: bool) -> Option<Interrupt> {
    const A: u8 = 4;
    const I: u8 = 2;
    const F: u8 = 1;
    let host = sysreg::HCR_E2H | sysreg::HCR_TGE;
    let hosted = state.system.regs[reg::HCR_EL2] & host == host;
    let taken = |interrupt: Interrupt, mask: u8| {
        if !state.has_el2() {
            return state.daif & mask == 0;
        }
        let target = target_el(Cause::Interrupt(interrupt), state);
        let el = state.context.el;
        // EL0 of the regime EL2&0 masks what goes to EL2.
        let masks = target == el || (el == 0 && hosted);
        target >= el && (!masks || state.daif & mask == 0)
    };
    if state.serror && taken(Interrupt::SError, A) {
        Some(Interrupt::SError)
    } else if fiq && taken(Interrupt::Fiq, F) {
        Some(Interrupt::Fiq)
    } else if irq && taken(Interrupt::Irq, I) {
        Some(Interrupt::Irq)
    } else {
        // A virtual IRQ goes before a virtual FIQ, as on QEMU's `max` (the
        // lockstep `el2-s2` of card Z20).
        let (virq, vfiq) = virtual_lines(state);
        if virq && state.daif & I == 0 {
            Some(Interrupt::VirtualIrq)
        } else if vfiq && state.daif & F == 0 {
            Some(Interrupt::VirtualFiq)
        } else {
            None
        }
    }
}

/// The virtual IRQ and FIQ lines (E9 of phase asahi): HCR_EL2.VI with IMO,
/// and VF with FMO, at EL1 and at EL0 while TGE is clear. Low on a model
/// without EL2, whose HCR_EL2 nothing writes.
#[inline]
pub fn virtual_lines(state: &State) -> (bool, bool) {
    let hcr = state.system.regs[reg::HCR_EL2];
    if hcr & (sysreg::HCR_VI | sysreg::HCR_VF) == 0 || state.host() {
        return (false, false);
    }
    (
        hcr & (sysreg::HCR_VI | sysreg::HCR_IMO) == sysreg::HCR_VI | sysreg::HCR_IMO,
        hcr & (sysreg::HCR_VF | sysreg::HCR_FMO) == sysreg::HCR_VF | sysreg::HCR_FMO,
    )
}

/// Whether a virtual interrupt line is high (`virtual_lines`), or the
/// machine raised an SError (`State::serror`, card Z22): the loop then
/// looks for an interrupt between blocks, and a `WFI` does not wait.
#[inline(always)]
pub fn virtual_pending(state: &State) -> bool {
    state.serror
        || state.system.regs[reg::HCR_EL2] & (sysreg::HCR_VI | sysreg::HCR_VF) != 0 && {
            let (virq, vfiq) = virtual_lines(state);
            virq || vfiq
        }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syndromes_are_class_length_and_iss() {
        assert_eq!(Exception::Undefined.syndrome(1), 0x0200_0000);
        assert_eq!(Exception::WaitTrap(false).syndrome(0), 0x07e0_0000);
        assert_eq!(Exception::WaitTrap(true).syndrome(0), 0x07e0_0001);
        assert_eq!(Exception::FpAccess.syndrome(0), 0x1fe0_0000);
        assert_eq!(Exception::IllegalState.syndrome(1), 0x3a00_0000);
        assert_eq!(Exception::SupervisorCall(0xe1).syndrome(0), 0x5600_00e1);
        // MRS X0, CTR_EL0 at EL0, as QEMU reports it.
        assert_eq!(Exception::SystemTrap(0x0032_c001).syndrome(0), 0x6232_c001);
        assert_eq!(
            Exception::InstructionAbort(EXTERNAL).syndrome(0),
            0x8200_0010
        );
        assert_eq!(
            Exception::InstructionAbort(EXTERNAL).syndrome(1),
            0x8600_0010
        );
        assert_eq!(
            Exception::InstructionAbort(ADDRESS_SIZE).syndrome(1),
            0x8600_0000
        );
        assert_eq!(Exception::PcAlignment.syndrome(1), 0x8a00_0000);
        let abort = |status, write, cache| Exception::DataAbort {
            status,
            write,
            cache,
            address: 0,
        };
        // A translation fault of level 3 at a load from EL0, a permission
        // fault of level 2 at a store from EL1, and DC ZVA.
        assert_eq!(abort(0x07, false, false).syndrome(0), 0x9200_0007);
        assert_eq!(abort(0x0e, true, false).syndrome(1), 0x9600_004e);
        assert_eq!(abort(0x21, true, true).syndrome(1), 0x9600_0161);
        assert_eq!(Exception::Breakpoint(0x3e8).syndrome(1), 0xf200_03e8);
    }

    #[test]
    fn the_vector_depends_on_the_source_and_on_the_kind() {
        let sync = Cause::Exception(Exception::Undefined);
        let irq = Cause::Interrupt(Interrupt::Irq);
        let fiq = Cause::Interrupt(Interrupt::Fiq);
        assert_eq!(vector_offset(sync, 1, 1, false), 0x000);
        assert_eq!(vector_offset(sync, 1, 1, true), 0x200);
        assert_eq!(vector_offset(sync, 0, 1, false), 0x400);
        assert_eq!(vector_offset(irq, 1, 1, true), 0x280);
        assert_eq!(vector_offset(fiq, 1, 1, false), 0x100);
        assert_eq!(vector_offset(irq, 0, 1, false), 0x480);
        assert_eq!(vector_offset(fiq, 0, 1, false), 0x500);
    }

    #[test]
    fn an_entry_saves_the_state_and_masks_everything() {
        let mut state = State::reset(0x4000_1000);
        state.system.regs[reg::VBAR_EL1] = 0x4008_0000;
        state.set_nzcv(0b1010);
        state.daif = 0b0100;
        state.context.el = 0;
        state.context.sp_sel = false;
        state.system.regs[reg::FAR_EL1] = 0x1234;
        enter(
            &mut state,
            Cause::Exception(Exception::SupervisorCall(7)),
            0x4000_1000,
        );
        assert_eq!(state.pc(), 0x4008_0400);
        // The flags are clear in the handler, and saved.
        assert_eq!(state.cpsr(), 0x3c5);
        assert_eq!(state.system.regs[reg::SPSR_EL1], 0xa000_0100);
        assert_eq!(state.system.regs[reg::ELR_EL1], 0x4000_1004);
        assert_eq!(state.system.regs[reg::ESR_EL1], 0x5600_0007);
        // A call leaves FAR_EL1 alone.
        assert_eq!(state.system.regs[reg::FAR_EL1], 0x1234);
        // A fault at EL1 with SP_EL1 returns to the instruction itself.
        enter(
            &mut state,
            Cause::Exception(Exception::PcAlignment),
            0x4008_0402,
        );
        assert_eq!(state.pc(), 0x4008_0200);
        assert_eq!(state.system.regs[reg::ELR_EL1], 0x4008_0402);
        assert_eq!(state.system.regs[reg::FAR_EL1], 0x4008_0402);
        assert_eq!(state.system.regs[reg::ESR_EL1], 0x8a00_0000);
        assert_eq!(state.system.regs[reg::SPSR_EL1], 0x3c5);
        // An interrupt leaves ESR_EL1 alone and returns to what did not run.
        state.context.sp_sel = false;
        enter(&mut state, Cause::Interrupt(Interrupt::Irq), 0x4000_2000);
        assert_eq!(state.pc(), 0x4008_0080);
        assert_eq!(state.system.regs[reg::ELR_EL1], 0x4000_2000);
        assert_eq!(state.system.regs[reg::ESR_EL1], 0x8a00_0000);
        assert_eq!(state.system.regs[reg::SPSR_EL1], 0x3c4);
        assert!(state.context.sp_sel);
    }

    #[test]
    fn a_return_restores_the_state_or_marks_it_illegal() {
        let mut state = State::reset(0);
        state.system.regs[reg::SPSR_EL1] = 0x6000_0140;
        state.system.regs[reg::ELR_EL1] = 0x4000_0040;
        exception_return(&mut state);
        assert_eq!(state.pc(), 0x4000_0040);
        assert_eq!(state.cpsr(), 0x6000_0140);
        assert_eq!((state.context.el, state.context.sp_sel), (0, false));
        // EL1 with SP_EL0, and the bits that PSTATE does not have are dropped.
        let mut state = State::reset(0);
        state.system.regs[reg::SPSR_EL1] = 0x0fc0_fc04;
        exception_return(&mut state);
        assert_eq!(state.cpsr(), 0x0000_0004);
        // A saved IL comes back.
        let mut state = State::reset(0);
        state.system.regs[reg::SPSR_EL1] = 0x0010_03c5;
        exception_return(&mut state);
        assert!(state.il);
        assert_eq!(state.cpsr(), 0x0010_03c5);
        // EL2, EL3, a reserved mode, EL0 with its own stack pointer selected,
        // and AArch32: the level and the stack pointer stay, IL is set, and
        // the flags and the masks still come from the saved state.
        for spsr in [0x3c9u64, 0x3cd, 0x3c2, 0x3c6, 0x3c1, 0x3d0, 0x3d3] {
            let mut state = State::reset(0);
            state.system.regs[reg::SPSR_EL1] = spsr | 0x9000_0000;
            state.system.regs[reg::ELR_EL1] = 0x40;
            exception_return(&mut state);
            assert!(state.il, "{spsr:#x}");
            assert_eq!(state.cpsr(), 0x9010_03c5, "{spsr:#x}");
            assert_eq!(state.pc(), 0x40);
        }
        assert!(return_is_legal(0x3c5, 1));
        assert!(return_is_legal(0x3c4, 1));
        assert!(return_is_legal(0x3c0, 1));
    }

    /// The probe of QEMU's exception return: for each saved state, the bits
    /// from 5 up that PSTATE takes from SPSR_EL1, one bit flipped at a time.
    #[test]
    fn a_return_takes_the_bits_of_pstate_that_qemu_takes() {
        let text = include_str!("../tests/qemu-cortex-a53-sysregs.txt");
        let mut lines = 0;
        for line in text.lines().filter(|line| line.starts_with("pstate")) {
            let field = |key: &str| {
                let value = line
                    .split_whitespace()
                    .find_map(|part| part.strip_prefix(key))
                    .unwrap_or_else(|| panic!("{line}: no {key}"));
                u64::from_str_radix(value, 16).unwrap()
            };
            let (base, follows, extra) = (field("spsr="), field("follows="), field("extra="));
            let (mut ours_follows, mut ours_extra) = (0u64, 0u64);
            for bit in 5..64 {
                let saved = base ^ (1 << bit);
                let mut state = State::reset(0);
                state.system.regs[reg::SPSR_EL1] = saved;
                exception_return(&mut state);
                let pstate = u64::from(state.cpsr());
                if (pstate ^ saved) & (1 << bit) == 0 {
                    ours_follows |= 1 << bit;
                }
                ours_extra |= pstate & !saved & !0x1f;
            }
            assert_eq!(ours_follows, follows, "{line}");
            assert_eq!(ours_extra, extra, "{line}");
            lines += 1;
        }
        assert_eq!(lines, 3);
    }

    #[test]
    fn a_line_is_taken_when_its_mask_is_clear_and_fiq_goes_first() {
        let mut state = State::reset(0);
        assert_eq!(pending(&state, true, true), None);
        state.daif = 0b1101;
        assert_eq!(pending(&state, true, false), Some(Interrupt::Irq));
        assert_eq!(pending(&state, false, true), None);
        state.daif = 0b1100;
        assert_eq!(pending(&state, true, true), Some(Interrupt::Fiq));
        assert_eq!(pending(&state, false, false), None);
        assert_eq!(target_el(Cause::Interrupt(Interrupt::Irq), &state), 1);
    }

    /// G1456 (phase macos-m1, card #3258): PSTATE masks an interrupt that
    /// goes from EL0 to EL2 in the regime EL2&0, and not one from EL1&0.
    #[test]
    fn el0_of_the_host_regime_masks_the_interrupts_of_el2() {
        use crate::sysreg::{APPLE_M1_ICESTORM, HCR_E2H, HCR_FMO, HCR_IMO, HCR_TGE};
        let mut state = State::reset_at_el2(0, &APPLE_M1_ICESTORM);
        for (hcr, el, masked) in [
            (HCR_E2H | HCR_TGE, 0, None),
            (HCR_E2H | HCR_TGE, 2, None),
            (HCR_E2H | HCR_IMO | HCR_FMO, 0, Some(Interrupt::Fiq)),
            (HCR_E2H | HCR_IMO | HCR_FMO, 1, Some(Interrupt::Fiq)),
        ] {
            state.system.regs[reg::HCR_EL2] = hcr;
            state.context.el = el;
            state.daif = 0xf;
            assert_eq!(pending(&state, true, true), masked, "{hcr:#x} EL{el}");
            state.daif = 0;
            assert_eq!(pending(&state, true, true), Some(Interrupt::Fiq));
            assert_eq!(pending(&state, false, false), None);
        }
    }
}
