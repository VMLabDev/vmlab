//! The architectural state of one hart that the core holds: the integer
//! registers, the PC, the privilege mode, the two counters (DESIGN.md G1,
//! G7b), and from card C3 the FP registers, `fcsr` and `mstatus`, whose FS
//! field the FP instructions read and set (G3c, R7). Card C4 adds the store
//! of the machine and supervisor CSRs (`csr::Csrs`).
//!
//! Sources read: L2 (volume I, "Programmers' Model for Base Integer ISA",
//! "F Standard Extension"; volume II, "Machine Counter/Timers", "Machine
//! Status Register"), L1 (`mstatus` at its reset in `sys_regs.sail`).

use vmlab_hv_tcg_ir::native::ScalarType;
use vmlab_hv_tcg_ir::native::regfile::{RegisterFile, Slot};

const fn x(name: &'static str) -> Slot {
    Slot {
        name,
        ty: ScalarType::Bits(64),
    }
}

/// The slot of `f0`: slot `F0 + n` is `fn`, the raw 64 bits with the NaN
/// box of a single.
pub const F0: usize = 32;
/// The slot of `fcsr`: `frm` in bits 7 to 5, `fflags` in bits 4 to 0.
pub const FCSR_SLOT: usize = 64;
/// The slot of `mstatus`.
pub const MSTATUS_SLOT: usize = 65;
/// The count of the slots that an exit writes back.
pub const SLOTS: usize = 66;
/// The slot of the PC at the entry of the block, after the others: a block
/// reads it as an input and never writes it back (phase 3c H3a). Its exits
/// name the next PC apart (`lift::Next`).
pub const PC_SLOT: usize = SLOTS;

/// The register file of a block: slot `n` is `xn`, then `f0` to `f31`,
/// `fcsr`, `mstatus` and the PC at the entry. The slot of `x0` exists so
/// that the numbers match, and no block reads or writes it (G3b).
pub const REGISTER_FILE: RegisterFile = RegisterFile {
    slots: &[
        x("x0"),
        x("x1"),
        x("x2"),
        x("x3"),
        x("x4"),
        x("x5"),
        x("x6"),
        x("x7"),
        x("x8"),
        x("x9"),
        x("x10"),
        x("x11"),
        x("x12"),
        x("x13"),
        x("x14"),
        x("x15"),
        x("x16"),
        x("x17"),
        x("x18"),
        x("x19"),
        x("x20"),
        x("x21"),
        x("x22"),
        x("x23"),
        x("x24"),
        x("x25"),
        x("x26"),
        x("x27"),
        x("x28"),
        x("x29"),
        x("x30"),
        x("x31"),
        x("f0"),
        x("f1"),
        x("f2"),
        x("f3"),
        x("f4"),
        x("f5"),
        x("f6"),
        x("f7"),
        x("f8"),
        x("f9"),
        x("f10"),
        x("f11"),
        x("f12"),
        x("f13"),
        x("f14"),
        x("f15"),
        x("f16"),
        x("f17"),
        x("f18"),
        x("f19"),
        x("f20"),
        x("f21"),
        x("f22"),
        x("f23"),
        x("f24"),
        x("f25"),
        x("f26"),
        x("f27"),
        x("f28"),
        x("f29"),
        x("f30"),
        x("f31"),
        x("fcsr"),
        x("mstatus"),
        x("pc"),
    ],
};

/// The privilege modes, by their architectural encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Privilege {
    User = 0,
    Supervisor = 1,
    Machine = 3,
}

/// The CSR numbers of the two counters that the core of C1 keeps.
pub const MCYCLE: u16 = 0xb00;
pub const MINSTRET: u16 = 0xb02;
/// The CSR numbers of the FP CSRs (card C3) and of `mstatus`.
pub const FFLAGS: u16 = 0x001;
pub const FRM: u16 = 0x002;
pub const FCSR: u16 = 0x003;
pub const MSTATUS: u16 = 0x300;

/// `mstatus` at the reset of the model: SXL and UXL of RV64, every other
/// field zero, so FS is Off.
pub const MSTATUS_RESET: u64 = 0xa_0000_0000;
/// The FS field of `mstatus`.
pub const MSTATUS_FS: u64 = 3 << 13;
/// What an FP instruction that changes the FP state sets in `mstatus`: FS
/// Dirty, and SD (the model's `dirty_fd_context`).
pub const MSTATUS_FP_DIRTY: u64 = MSTATUS_FS | 1 << 63;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct State {
    /// `x[0]` is always zero.
    pub x: [u64; 32],
    pub pc: u64,
    pub privilege: Privilege,
    /// `mcycle`: one per retired instruction (G7b).
    pub cycle: u64,
    /// `minstret`.
    pub instret: u64,
    /// `f0` to `f31`, raw: a single is NaN-boxed (G3c).
    pub f: [u64; 32],
    /// `fcsr`: `frm` and `fflags`, 8 bits.
    pub fcsr: u64,
    /// `mstatus`, as one stored value (G4): `sstatus` is a view of it.
    pub mstatus: u64,
    /// The other machine and supervisor CSRs (card C4).
    pub csr: crate::csr::Csrs,
}

impl Default for State {
    fn default() -> Self {
        Self {
            x: [0; 32],
            pc: 0x8000_0000,
            privilege: Privilege::Machine,
            cycle: 0,
            instret: 0,
            f: [0; 32],
            fcsr: 0,
            mstatus: MSTATUS_RESET,
            csr: crate::csr::Csrs::default(),
        }
    }
}

impl State {
    /// The value of the register slot `slot` of `REGISTER_FILE`.
    pub fn slot(&self, slot: usize) -> u64 {
        match slot {
            0..F0 => self.x[slot],
            F0..FCSR_SLOT => self.f[slot - F0],
            FCSR_SLOT => self.fcsr,
            MSTATUS_SLOT => self.mstatus,
            PC_SLOT => self.pc,
            _ => unreachable!("no register slot {slot}"),
        }
    }

    /// Write the register slot `slot` of `REGISTER_FILE`.
    pub fn set_slot(&mut self, slot: usize, value: u64) {
        match slot {
            0..F0 => self.x[slot] = value,
            F0..FCSR_SLOT => self.f[slot - F0] = value,
            FCSR_SLOT => self.fcsr = value,
            MSTATUS_SLOT => self.mstatus = value,
            _ => unreachable!("no register slot {slot}"),
        }
    }

    /// Count `n` retired instructions.
    pub fn retire(&mut self, n: u64) {
        self.cycle = self.cycle.wrapping_add(n);
        self.instret = self.instret.wrapping_add(n);
    }
}
