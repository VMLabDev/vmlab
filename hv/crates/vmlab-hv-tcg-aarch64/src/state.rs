//! The register file of an aarch64 CPU as numbered slots (R11), and the
//! state that is not in a slot.
//!
//! Sources read: none beyond the public register names. The layout is ours.
//! The system registers are in `sysreg.rs`.

use crate::sysreg::{self, CpuModel, Extensions, System, V8_0, reg};
use vmlab_hv_tcg_ir::native::ScalarType;
use vmlab_hv_tcg_ir::native::regfile::{RegisterFile, Slot};

/// Slot numbers. A slot enters a block as the graph input of its number.
pub mod slot {
    /// X0 to X30 are the slots 0 to 30.
    pub const X0: usize = 0;
    pub const X30: usize = 30;
    /// The stack pointer of each exception level. EL2 has a slot so that a
    /// later machine with EL2 changes no numbering (DESIGN.md G4).
    pub const SP_EL0: usize = 31;
    pub const SP_EL1: usize = 32;
    pub const SP_EL2: usize = 33;
    pub const PC: usize = 34;
    /// The flags are lazy (card #1142, `crate::flags`): a kind of four
    /// bits and two operands of 64 bits, from which N, Z, C and V follow.
    pub const FLAGS_KIND: usize = 35;
    pub const FLAGS_A: usize = 36;
    pub const FLAGS_B: usize = 37;
    /// V0 to V31 are the slots 38 to 69.
    pub const V0: usize = 38;
    pub const FPCR: usize = 70;
    pub const FPSR: usize = 71;
    /// The slots of the architectural state: those that a snapshot keeps.
    /// The slots after them are copies that `State::refresh` makes.
    pub const ARCHITECTURAL: usize = 72;
    /// Copies of the two instruction keys of pointer authentication,
    /// APIAKey and APIBKey, low and high half, and of the code field of
    /// each in each half of the address space (bit 55 of a pointer clear,
    /// set) in the regime of the level now: the bits that hold the code,
    /// from the top (55 with a tag, else 63) to the bottom (64 - TxSZ), or
    /// zero where SCTLR does not enable the key. `State::refresh` writes
    /// them from the system registers, and no block writes them: a block
    /// signs and checks with them inline (card 1528, `lift::pauth`).
    pub const PAC_IA_LO: usize = 72;
    pub const PAC_IA_HI: usize = 73;
    pub const PAC_IB_LO: usize = 74;
    pub const PAC_IB_HI: usize = 75;
    pub const PAC_IA_FIELD: usize = 76;
    pub const PAC_IB_FIELD: usize = 78;
    /// The same copies of the two data keys, APDAKey and APDBKey (card
    /// #2916). Their fields end at the tag for data addresses.
    pub const PAC_DA_LO: usize = 80;
    pub const PAC_DA_HI: usize = 81;
    pub const PAC_DB_LO: usize = 82;
    pub const PAC_DB_HI: usize = 83;
    pub const PAC_DA_FIELD: usize = 84;
    pub const PAC_DB_FIELD: usize = 86;
    /// The bits that `XPACI` and `XPACD` make the extension of bit 55, in
    /// each half: the code field of an instruction and of a data address,
    /// zero while SCTLR enables none of the four keys.
    pub const PAC_STRIP_I: usize = 88;
    pub const PAC_STRIP_D: usize = 90;
    pub const COUNT: usize = 92;
    /// The slots of one word, bit `n` for the slot `n`: every slot but
    /// those of V0 to V31. Their high halves are 0 in every state, which
    /// compiled code counts on (`jit::Shape::narrow`, 3e card #1213).
    pub const NARROW: u128 = ((1u128 << COUNT) - 1) & !(((1u128 << 32) - 1) << V0);
}

const fn bits(name: &'static str, width: u16) -> Slot {
    Slot {
        name,
        ty: ScalarType::Bits(width),
    }
}

static SLOTS: [Slot; slot::COUNT] = [
    bits("x0", 64),
    bits("x1", 64),
    bits("x2", 64),
    bits("x3", 64),
    bits("x4", 64),
    bits("x5", 64),
    bits("x6", 64),
    bits("x7", 64),
    bits("x8", 64),
    bits("x9", 64),
    bits("x10", 64),
    bits("x11", 64),
    bits("x12", 64),
    bits("x13", 64),
    bits("x14", 64),
    bits("x15", 64),
    bits("x16", 64),
    bits("x17", 64),
    bits("x18", 64),
    bits("x19", 64),
    bits("x20", 64),
    bits("x21", 64),
    bits("x22", 64),
    bits("x23", 64),
    bits("x24", 64),
    bits("x25", 64),
    bits("x26", 64),
    bits("x27", 64),
    bits("x28", 64),
    bits("x29", 64),
    bits("x30", 64),
    bits("sp_el0", 64),
    bits("sp_el1", 64),
    bits("sp_el2", 64),
    bits("pc", 64),
    bits("flags_kind", 4),
    bits("flags_a", 64),
    bits("flags_b", 64),
    bits("v0", 128),
    bits("v1", 128),
    bits("v2", 128),
    bits("v3", 128),
    bits("v4", 128),
    bits("v5", 128),
    bits("v6", 128),
    bits("v7", 128),
    bits("v8", 128),
    bits("v9", 128),
    bits("v10", 128),
    bits("v11", 128),
    bits("v12", 128),
    bits("v13", 128),
    bits("v14", 128),
    bits("v15", 128),
    bits("v16", 128),
    bits("v17", 128),
    bits("v18", 128),
    bits("v19", 128),
    bits("v20", 128),
    bits("v21", 128),
    bits("v22", 128),
    bits("v23", 128),
    bits("v24", 128),
    bits("v25", 128),
    bits("v26", 128),
    bits("v27", 128),
    bits("v28", 128),
    bits("v29", 128),
    bits("v30", 128),
    bits("v31", 128),
    bits("fpcr", 32),
    bits("fpsr", 32),
    bits("pac_ia_lo", 64),
    bits("pac_ia_hi", 64),
    bits("pac_ib_lo", 64),
    bits("pac_ib_hi", 64),
    bits("pac_ia_field0", 64),
    bits("pac_ia_field1", 64),
    bits("pac_ib_field0", 64),
    bits("pac_ib_field1", 64),
    bits("pac_da_lo", 64),
    bits("pac_da_hi", 64),
    bits("pac_db_lo", 64),
    bits("pac_db_hi", 64),
    bits("pac_da_field0", 64),
    bits("pac_da_field1", 64),
    bits("pac_db_field0", 64),
    bits("pac_db_field1", 64),
    bits("pac_strip_i0", 64),
    bits("pac_strip_i1", 64),
    bits("pac_strip_d0", 64),
    bits("pac_strip_d1", 64),
];

/// The register file that every aarch64 block reads and writes.
pub static REGISTER_FILE: RegisterFile = RegisterFile { slots: &SLOTS };

/// What decides how a block is lifted and is not a slot: a block is cached
/// under its PC and this value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Context {
    /// The exception level, 0 to 2. EL3 is never built (G4).
    pub el: u8,
    /// PSTATE.SP: the stack pointer of the current level, not SP_EL0.
    pub sp_sel: bool,
    /// FP and AdvSIMD instructions run at this level: CPACR_EL1.FPEN allows
    /// them. Otherwise each one traps.
    pub fp: bool,
    /// TCR.TBI0 and TBI1 of the regime as the bits 0 and 1, as they hold
    /// for an instruction address (`mmu::tbi_of_instructions`): a branch to
    /// a register drops the top byte of its target in the half that has its
    /// bit set (card C8).
    pub tbi: u8,
    /// Every access that is not aligned to its size faults: the MMU is off
    /// (all memory is Device memory) or SCTLR_EL1.A is set. A block lifted
    /// without it checks no alignment before an access, and the access
    /// itself asks for the alignment of Device memory where its page is
    /// Device memory (card S4).
    pub strict: bool,
    /// PSTATE.UAO at EL1 (N6): `LDTR` and `STTR` are accesses of EL1.
    pub uao: bool,
    /// The CPU has LSE2 (N10): an ordered load or store that is not
    /// aligned to its size faults only where it leaves its 16 bytes, or
    /// where the memory asks for the alignment.
    pub lse2: bool,
    /// SCTLR_EL1.nAA on a CPU with LSE2 (N10): not where it leaves its 16
    /// bytes either.
    pub naa: bool,
    /// The level is a guest's under EL2 (E9 of phase asahi): a model with
    /// EL2, at EL1, or at EL0 while HCR_EL2.TGE is clear. The bits of EL2
    /// can trap a register there, so a block reads none inside itself
    /// that one could trap (`sysreg::hyp_trappable`).
    pub guest: bool,
    /// SPRR is on, and GXF is, on a model with them (`crate::gxf`): their
    /// registers are then words of the state that a block reads inside
    /// itself (`crate::stored`, card #3123).
    pub sprr: bool,
    pub gxf: bool,
    /// `DC ZVA` runs at this level: SCTLR.DZE allows it at EL0, and in a
    /// guest HCR_EL2.TDZ does not trap it. A block then clears the memory
    /// itself (card #3123).
    pub zva: bool,
    /// `State::apctl` holds the register: a block then reads it inside
    /// itself (card #3123).
    pub apctl: bool,
}

impl Context {
    /// The slot that `SP` names in this context.
    pub fn sp_slot(self) -> usize {
        match (self.sp_sel, self.el) {
            (false, _) | (true, 0) => slot::SP_EL0,
            (true, 1) => slot::SP_EL1,
            (true, _) => slot::SP_EL2,
        }
    }
}

/// Whether an access that is not aligned to its size always faults under
/// `sctlr`, the SCTLR_EL1 of the regime: the MMU is off, which makes all
/// memory Device memory, or the A bit is set. What `Context::strict` holds,
/// and what `Mmu::controls` says the same way.
pub fn strict_alignment(sctlr: u64) -> bool {
    sctlr & crate::sysreg::sctlr::M == 0 || sctlr & crate::sysreg::sctlr::A != 0
}

/// `State::retired` where the count is not known: the thunk of compiled code
/// asks the register hook in the middle of a run (card #3784). The hook then
/// answers only what does not depend on the count.
pub const UNCOUNTED: u64 = u64::MAX;

/// The state of one CPU. Every slot is a `u128`, so that the slot executor
/// copies values in and out without a case per type. A value is always
/// inside the width of its slot.
#[derive(Clone, Debug)]
pub struct State {
    pub slots: [u128; slot::COUNT],
    pub context: Context,
    /// PSTATE.D, A, I and F as the bits 3 to 0.
    pub daif: u8,
    /// PSTATE.IL: the next instruction takes the Illegal Execution State
    /// exception.
    pub il: bool,
    /// Bit 13 of PSTATE in the layout of an SPSR. It does nothing on this
    /// CPU. QEMU's `cortex-a53` takes it from SPSR_EL1 at an exception return
    /// to a state that does not exist, shows it in CPSR and saves it at the
    /// next exception (the probe, `tests/qemu-cortex-a53-sysregs.txt`). We
    /// keep it so that our PSTATE is QEMU's (DESIGN.md P2, U1).
    pub pstate13: bool,
    /// PSTATE.PAN (N1): a privileged data access to a page that EL0 can
    /// access faults. Only on a CPU model with `Extensions::PAN`.
    pub pan: bool,
    /// PSTATE.UAO (N6). Only on a CPU model with `Extensions::UAO`.
    pub uao: bool,
    /// PSTATE.DIT (phase-aarch64-v8x N9): stored, and nothing here takes
    /// a time that depends on data. Bit 24 of an SPSR. Only a model with
    /// DIT sets it.
    pub dit: bool,
    /// PSTATE.SSBS (N13): stored, this core does not speculate. Bit 12 of
    /// an SPSR. Only a model with SSBS sets it.
    pub ssbs: bool,
    /// PSTATE.BTYPE (BTI, N16 of phase-aarch64-v8x): the kind of the
    /// indirect branch that the last instruction was, which the next one
    /// is checked against where its page is guarded. Bits 11 and 10 of an
    /// SPSR. Only a model with `Extensions::BTI` sets it.
    pub btype: u8,
    /// PSTATE.BTYPE while the instruction that it is checked against runs:
    /// the loop clears `btype` before it runs that instruction alone, and
    /// an exception that the instruction takes saves this value in its
    /// SPSR, as it would save PSTATE.BTYPE (`exception::enter`). Not part
    /// of the architectural state, and 0 between two instructions.
    pub btype_held: u8,
    /// The instructions that the CPU had run, the one that asks included,
    /// when it last asked the register hook of its machine
    /// (`exec::Hooks::register`): the Apple PMU counts from it (phase
    /// asahi N13, card Z6). [`UNCOUNTED`] while the thunk of compiled code
    /// asks. Not part of the architectural state.
    pub retired: u64,
    /// SPRR and GXF on a model with `Extensions::GXF` (phase asahi N21,
    /// N22, card Z18): the guarded state and the registers that are not
    /// rows of the table (`crate::gxf`).
    pub gxf: crate::gxf::Gxf,
    /// The matrix instructions on a model with `Extensions::AMX` (card
    /// #2974): the control registers, and the registers between SET and
    /// CLR (`crate::amx`).
    pub amx: crate::amx::Amx,
    /// A physical SError that the machine raised and the CPU has not taken
    /// yet (phase asahi N29, card Z22): `exception::pending` takes it when
    /// PSTATE.A and the routing allow, and the entry clears it.
    pub serror: bool,
    /// SCTLR's EnIA, EnIB, EnDA and EnDB are the enables of EL0 alone: above
    /// EL0 the four keys are on whatever the bits say (`helpers::pauth::
    /// enabled`). A register of the machine sets it, the Apple mode of
    /// `apple-m1` (phase macos-m1, card #2836, S27), and whoever sets it
    /// calls `refresh_pac`. Off after a reset, and on every other model.
    pub pac_el0_enables: bool,
    /// What `APCTL_EL1` of `apple-m1` reads as, while `Context::apctl` is
    /// set (`set_apctl`). The machine holds the register.
    pub apctl: u64,
    /// The system registers.
    pub system: System,
}

impl Default for State {
    fn default() -> Self {
        Self::reset(0)
    }
}

impl State {
    /// The state after a reset into EL1 with SP_EL1 and every interrupt
    /// masked, as the `virt` machine starts its firmware (DESIGN.md G4, V2).
    /// A model with EL2 starts at EL1 too: the entry level is the machine's
    /// (`reset_at_el2`).
    pub fn reset(pc: u64) -> Self {
        Self::reset_as(pc, &V8_0)
    }

    /// As `reset`, for the CPU that `model` describes.
    pub fn reset_as(pc: u64, model: &'static CpuModel) -> Self {
        let mut state = Self {
            slots: [0; slot::COUNT],
            context: Context {
                el: 1,
                sp_sel: true,
                fp: false,
                tbi: 0,
                strict: true,
                uao: false,
                lse2: false,
                naa: false,
                guest: false,
                sprr: false,
                gxf: false,
                zva: false,
                apctl: false,
            },
            daif: 0xf,
            il: false,
            pstate13: false,
            pan: false,
            uao: false,
            dit: false,
            ssbs: false,
            btype: 0,
            btype_held: 0,
            retired: 0,
            gxf: crate::gxf::Gxf::default(),
            amx: crate::amx::Amx::default(),
            serror: false,
            pac_el0_enables: false,
            apctl: 0,
            system: System::reset(model),
        };
        state.set_pc(pc);
        state.refresh();
        state
    }

    /// As `reset_as`, at EL2 with SP_EL2, for a model with EL2 (E1 of phase
    /// asahi): where the real chip starts its boot stage.
    pub fn reset_at_el2(pc: u64, model: &'static CpuModel) -> Self {
        let mut state = Self::reset_as(pc, model);
        assert!(state.has_el2(), "{} has no EL2", model.name);
        state.context.el = 2;
        state.refresh();
        state
    }

    /// Bring the part of the context that follows from the system registers
    /// up to date. Whoever changes the level, CPACR_EL1, TCR_EL1, or on a
    /// model with EL2 HCR_EL2 and the registers of EL2, or SPRR_CONFIG_EL1
    /// and GXF_CONFIG_EL1, calls this.
    pub fn refresh(&mut self) {
        let host = self.host();
        let regs = &self.system.regs;
        let (cpacr, tcr, sctlr) = if host {
            (
                regs[reg::CPTR_EL2],
                regs[reg::TCR_EL2],
                regs[reg::SCTLR_EL2],
            )
        } else {
            (
                regs[reg::CPACR_EL1],
                regs[reg::TCR_EL1],
                regs[reg::SCTLR_EL1],
            )
        };
        // CPTR_EL2 has the layout of CPACR_EL1 with E2H set (E4 of phase
        // asahi): FPEN 1 traps EL0 alone.
        let fpen = (cpacr >> 20) & 3;
        self.context.fp = fpen == 3 || (fpen == 1 && self.context.el != 0);
        // In the regime of EL1 on a model with EL2, CPTR_EL2 traps FP to
        // EL2 too: with E2H set, while FPEN has its bit 0 clear (E5 of phase
        // asahi). `exception::target_el` sends that trap to EL2.
        if crate::exception::cptr_traps_fp(self) {
            self.context.fp = false;
        }
        self.context.tbi = crate::mmu::tbi_of_instructions(tcr);
        self.context.strict = strict_alignment(sctlr);
        // `LDTR` and `STTR` at EL2 are accesses of EL0 only while TGE is
        // set: EL0 then runs in the regime of EL2 (E5 of phase asahi).
        let el2_privileged = self.context.el == 2 && regs[reg::HCR_EL2] & sysreg::HCR_TGE == 0;
        self.context.uao = (self.uao || el2_privileged) && self.context.el != 0;
        self.context.lse2 = self.system.model.extensions.contains(Extensions::LSE2);
        self.context.naa = self.context.lse2 && sctlr & crate::sysreg::sctlr::NAA != 0;
        self.context.guest = !host && self.has_el2();
        let gxf = crate::gxf::present(self);
        self.context.sprr = gxf && self.gxf.sprr_on();
        self.context.gxf = gxf && self.gxf.gxf_on();
        // The rule of `exec::operation` and `exec::hyp_traps_operation`.
        let trapped = self.context.guest && self.system.regs[reg::HCR_EL2] & sysreg::HCR_TDZ != 0;
        let allowed = self.context.el != 0 || sctlr & crate::sysreg::sctlr::DZE != 0;
        self.context.zva = allowed && !trapped;
        self.refresh_pac();
    }

    /// The machine read or wrote its `APCTL_EL1`, which holds `value`: from
    /// now on compiled code reads it from here. Each access that the machine
    /// serves calls this. The register belongs to one CPU and no other
    /// writes it. A new state, after a reset or a restore, holds no value,
    /// and its first read goes to the machine.
    pub fn set_apctl(&mut self, value: u64) {
        self.apctl = value;
        self.context.apctl = true;
    }

    /// Bring the copies of the keys of pointer authentication and of their
    /// code fields (`slot::PAC_IA_LO` to the last slot) up to date with the
    /// system registers and the level (card 1528).
    pub fn refresh_pac(&mut self) {
        let copies = crate::helpers::pauth::key_copies(self);
        self.slots[slot::PAC_IA_LO..slot::COUNT]
            .iter_mut()
            .zip(copies)
            .for_each(|(slot, copy)| *slot = copy.into());
    }

    /// Whether the current level runs in the regime of EL2 (E6 of phase
    /// asahi): at EL2, and at EL0 while HCR_EL2.TGE is set. Its control
    /// registers are then those of EL2: SCTLR_EL2, TCR_EL2, CPTR_EL2,
    /// CNTHCTL_EL2. Never on a model without EL2, where nothing writes
    /// HCR_EL2.
    #[inline]
    pub fn host(&self) -> bool {
        match self.context.el {
            0 => self.system.regs[reg::HCR_EL2] & sysreg::HCR_TGE != 0,
            1 => false,
            _ => true,
        }
    }

    /// The SCTLR of the regime of the current level: its EL0 controls
    /// (UMA, UCT, DZE, UCI, nTWI, nTWE) are those that EL0 runs under.
    #[inline]
    pub fn sctlr(&self) -> u64 {
        self.system.regs[if self.host() {
            reg::SCTLR_EL2
        } else {
            reg::SCTLR_EL1
        }]
    }

    /// The control of EL0's access to the counters and timers of the
    /// regime: CNTHCTL_EL2 (with E2H set) in the regime of EL2, else
    /// CNTKCTL_EL1.
    #[inline]
    pub fn cntkctl(&self) -> u64 {
        self.system.regs[if self.host() {
            reg::CNTHCTL_EL2
        } else {
            reg::CNTKCTL_EL1
        }]
    }

    /// CNTVOFF_EL2, the count that the virtual counter and the virtual
    /// timer of EL1 are behind the system counter (E9 of phase asahi): 0
    /// on a model without EL2.
    #[inline]
    pub fn virtual_offset(&self) -> u64 {
        if self.has_el2() {
            self.system.regs[reg::CNTVOFF_EL2]
        } else {
            0
        }
    }

    /// Whether the model has EL2 (phase asahi E3 to E8).
    #[inline]
    pub fn has_el2(&self) -> bool {
        self.system.model.extensions.contains(Extensions::EL2)
    }

    /// `address` as a PC: with TCR.TBI of its half set, the top byte is the
    /// bit 55 repeated.
    pub fn untagged(&self, address: u64) -> u64 {
        let upper = address & (1 << 55) != 0;
        if self.context.tbi & (1 << u8::from(upper)) == 0 {
            address
        } else if upper {
            address | 0xff << 56
        } else {
            address & !(0xff << 56)
        }
    }

    /// The width of a physical address, from ID_AA64MMFR0_EL1.PARange.
    pub fn physical_address_bits(&self) -> u32 {
        let range = self.system.regs[crate::sysreg::index("ID_AA64MMFR0_EL1")] & 15;
        [32, 36, 40, 42, 44, 48, 52]
            .get(range as usize)
            .copied()
            .unwrap_or(48)
    }

    /// Set CPACR_EL1.FPEN so that FP and AdvSIMD run at EL0 and EL1.
    pub fn enable_fp(&mut self) {
        self.system.regs[reg::CPACR_EL1] |= 3 << 20;
        self.refresh();
    }

    /// X0 to X30. Register 31 is not an X register: use `sp` or zero.
    pub fn x(&self, n: usize) -> u64 {
        assert!(n <= slot::X30, "X{n} does not exist");
        self.slots[slot::X0 + n] as u64
    }

    pub fn set_x(&mut self, n: usize, value: u64) {
        assert!(n <= slot::X30, "X{n} does not exist");
        self.slots[slot::X0 + n] = value.into();
    }

    /// The stack pointer that the current context selects.
    pub fn sp(&self) -> u64 {
        self.slots[self.context.sp_slot()] as u64
    }

    pub fn set_sp(&mut self, value: u64) {
        self.slots[self.context.sp_slot()] = value.into();
    }

    pub fn pc(&self) -> u64 {
        self.slots[slot::PC] as u64
    }

    pub fn set_pc(&mut self, value: u64) {
        self.slots[slot::PC] = value.into();
    }

    /// The whole of V0 to V31.
    pub fn v(&self, n: usize) -> u128 {
        assert!(n < 32, "V{n} does not exist");
        self.slots[slot::V0 + n]
    }

    pub fn set_v(&mut self, n: usize, value: u128) {
        assert!(n < 32, "V{n} does not exist");
        self.slots[slot::V0 + n] = value;
    }

    pub fn fpcr(&self) -> u32 {
        self.slots[slot::FPCR] as u32
    }

    pub fn set_fpcr(&mut self, value: u32) {
        self.slots[slot::FPCR] = value.into();
    }

    pub fn fpsr(&self) -> u32 {
        self.slots[slot::FPSR] as u32
    }

    pub fn set_fpsr(&mut self, value: u32) {
        self.slots[slot::FPSR] = value.into();
    }

    /// N, Z, C and V as the bits 3 to 0, computed from the lazy flag
    /// slots.
    pub fn nzcv(&self) -> u8 {
        crate::flags::nzcv(
            self.slots[slot::FLAGS_KIND] as u8,
            self.slots[slot::FLAGS_A] as u64,
            self.slots[slot::FLAGS_B] as u64,
        )
    }

    /// Set the flags as the explicit kind.
    pub fn set_nzcv(&mut self, nzcv: u8) {
        self.slots[slot::FLAGS_KIND] = crate::flags::EXPLICIT.into();
        self.slots[slot::FLAGS_A] = u128::from(nzcv & 15);
        self.slots[slot::FLAGS_B] = 0;
    }

    /// PSTATE in the layout of an SPSR, which is also what a debugger calls
    /// CPSR: NZCV in the bits 31 to 28, DAIF in 9 to 6, the level in 3 to 2
    /// and PSTATE.SP in bit 0. PSTATE.IL is bit 20, DIT 24, UAO 23, PAN 22
    /// and SSBS 12. BTYPE is the bits 11 and 10.
    pub fn cpsr(&self) -> u32 {
        (u32::from(self.nzcv()) << 28)
            | (u32::from(self.uao) << 23)
            | (u32::from(self.pan) << 22)
            | (u32::from(self.il) << 20)
            | (u32::from(self.dit) << 24)
            | (u32::from(self.pstate13) << 13)
            | (u32::from(self.ssbs) << 12)
            | (u32::from(self.btype & 3) << 10)
            | (u32::from(self.daif & 0xf) << 6)
            | (u32::from(self.context.el & 3) << 2)
            | u32::from(self.context.sp_sel)
    }
}

/// Two states are equal when their architectural state is: the flags by
/// their value, whatever kind and operands they are kept as.
impl PartialEq for State {
    fn eq(&self, other: &Self) -> bool {
        let flags = slot::FLAGS_KIND..=slot::FLAGS_B;
        self.slots
            .iter()
            .zip(&other.slots)
            .enumerate()
            .all(|(index, (a, b))| flags.contains(&index) || a == b)
            && self.nzcv() == other.nzcv()
            && self.context == other.context
            && self.daif == other.daif
            && self.il == other.il
            && self.pstate13 == other.pstate13
            && self.pan == other.pan
            && self.uao == other.uao
            && self.dit == other.dit
            && self.ssbs == other.ssbs
            && self.btype == other.btype
            && self.gxf == other.gxf
            && self.amx == other.amx
            && self.pac_el0_enables == other.pac_el0_enables
            && self.apctl == other.apctl
            && self.system == other.system
    }
}

impl Eq for State {}

impl State {
    /// PSTATE.DIT and PSTATE.SSBS from a value in the layout of an SPSR,
    /// each where the model has it.
    pub fn take_dit_ssbs(&mut self, spsr: u64) {
        self.dit = spsr & (1 << 24) != 0 && sysreg::DIT.holds(&self.system);
        self.ssbs = spsr & (1 << 12) != 0 && sysreg::SSBS.holds(&self.system);
    }

    /// Put a PSTATE in the layout of `cpsr` into the state. The stack
    /// pointers stay in their slots. `false`: the value names no state of
    /// this CPU (AArch32, EL3, EL2 on a model without it, a reserved mode),
    /// and nothing changes.
    pub fn set_cpsr(&mut self, cpsr: u32) -> bool {
        let level = (cpsr >> 2) as u8 & 3;
        let highest = if self.has_el2() { 2 } else { 1 };
        if cpsr & 0x12 != 0 || level > highest || (level == 0 && cpsr & 1 != 0) {
            return false;
        }
        self.set_nzcv((cpsr >> 28) as u8);
        self.daif = (cpsr >> 6) as u8 & 0xf;
        self.il = cpsr & (1 << 20) != 0;
        self.pstate13 = cpsr & (1 << 13) != 0;
        self.set_pan_uao(cpsr);
        self.take_dit_ssbs(cpsr.into());
        self.take_btype(cpsr.into());
        self.context.el = level;
        self.context.sp_sel = cpsr & 1 != 0;
        self.refresh();
        true
    }
}

impl State {
    /// PSTATE.BTYPE from the bits 11 and 10 of a value in the layout of an
    /// SPSR, where the model has BTI (N16).
    pub fn take_btype(&mut self, spsr: u64) {
        self.btype = if self.system.model.extensions.contains(Extensions::BTI) {
            (spsr >> 10) as u8 & 3
        } else {
            0
        };
    }

    /// PSTATE.PAN and UAO from the bits 22 and 23 of a saved PSTATE, each
    /// where the CPU model has it. The caller refreshes the context.
    pub fn set_pan_uao(&mut self, saved: u32) {
        let extensions = self.system.model.extensions;
        self.pan = saved & (1 << 22) != 0 && extensions.contains(Extensions::PAN);
        self.uao = saved & (1 << 23) != 0 && extensions.contains(Extensions::UAO);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_narrow_slots_are_those_of_one_word() {
        for (n, slot) in SLOTS.iter().enumerate() {
            let one_word = matches!(slot.ty, ScalarType::Bits(width) if width <= 64);
            assert_eq!(slot::NARROW >> n & 1 == 1, one_word, "{}", slot.name);
        }
        assert_eq!(slot::NARROW >> slot::COUNT, 0);
    }

    #[test]
    fn the_layout_matches_the_slot_numbers() {
        assert_eq!(REGISTER_FILE.len(), slot::COUNT);
        assert_eq!(SLOTS[slot::X30].name, "x30");
        assert_eq!(SLOTS[slot::SP_EL1].name, "sp_el1");
        assert_eq!(SLOTS[slot::PC].name, "pc");
        assert_eq!(SLOTS[slot::FLAGS_B].name, "flags_b");
        assert_eq!(SLOTS[slot::V0].name, "v0");
        assert_eq!(SLOTS[slot::V0 + 31].name, "v31");
        assert_eq!(SLOTS[slot::FPSR].name, "fpsr");
        assert_eq!(SLOTS[slot::ARCHITECTURAL].name, "pac_ia_lo");
        assert_eq!(SLOTS[slot::PAC_IB_HI].name, "pac_ib_hi");
        assert_eq!(SLOTS[slot::PAC_IA_FIELD + 1].name, "pac_ia_field1");
        assert_eq!(SLOTS[slot::PAC_IB_FIELD + 1].name, "pac_ib_field1");
        assert_eq!(slot::PAC_IB_FIELD + 2, slot::PAC_DA_LO);
        assert_eq!(SLOTS[slot::PAC_DB_HI].name, "pac_db_hi");
        assert_eq!(SLOTS[slot::PAC_DB_FIELD + 1].name, "pac_db_field1");
        assert_eq!(SLOTS[slot::PAC_STRIP_D + 1].name, "pac_strip_d1");
        assert_eq!(slot::PAC_STRIP_D + 2, slot::COUNT);
        assert_eq!(SLOTS[slot::FLAGS_KIND].ty, ScalarType::Bits(4));
        assert_eq!(SLOTS[slot::V0].ty, ScalarType::Bits(128));
    }

    #[test]
    fn reset_is_el1h_with_interrupts_masked() {
        let mut state = State::reset(0x4000_0000);
        assert_eq!(state.cpsr(), 0x3c5);
        assert_eq!(state.pc(), 0x4000_0000);
        state.set_nzcv(0b0110);
        assert_eq!(state.cpsr(), 0x6000_03c5);
        assert_eq!(state.nzcv(), 0b0110);
        state.set_sp(0x1000);
        assert_eq!(state.slots[slot::SP_EL1], 0x1000);
        state.context.sp_sel = false;
        assert_eq!(state.sp(), 0);
        let context = |el| Context {
            el,
            sp_sel: true,
            fp: false,
            tbi: 0,
            strict: true,
            uao: false,
            lse2: false,
            naa: false,
            guest: false,
            sprr: false,
            gxf: false,
            zva: false,
            apctl: false,
        };
        assert_eq!(context(0).sp_slot(), slot::SP_EL0);
        assert_eq!(context(2).sp_slot(), slot::SP_EL2);
    }

    #[test]
    fn fp_follows_cpacr_and_the_level() {
        let mut state = State::reset(0);
        assert!(!state.context.fp);
        // FPEN 1: EL1 only.
        state.system.regs[reg::CPACR_EL1] = 1 << 20;
        state.refresh();
        assert!(state.context.fp);
        state.context.el = 0;
        state.refresh();
        assert!(!state.context.fp);
        // FPEN 2 traps both levels, FPEN 3 none.
        state.system.regs[reg::CPACR_EL1] = 2 << 20;
        state.context.el = 1;
        state.refresh();
        assert!(!state.context.fp);
        state.enable_fp();
        state.context.el = 0;
        state.refresh();
        assert!(state.context.fp);
    }

    #[test]
    fn a_cpsr_goes_into_the_state_and_back() {
        let mut state = State::reset(0);
        for cpsr in [0x3c5u32, 0x3c4, 0x6000_0000, 0x9010_2345, 0x0000_0080] {
            assert!(state.set_cpsr(cpsr), "{cpsr:#x}");
            assert_eq!(state.cpsr(), cpsr);
        }
        // EL2, AArch32, a reserved mode and EL0 with PSTATE.SP set.
        for cpsr in [0x3c9u32, 0x3d0, 0x3c2, 0x3c1] {
            assert!(!state.set_cpsr(cpsr), "{cpsr:#x}");
            assert_eq!(state.cpsr(), 0x80);
        }
    }
}
