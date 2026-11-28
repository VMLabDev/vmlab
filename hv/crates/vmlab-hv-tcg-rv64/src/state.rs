//! The architectural state of one hart that the core of card C1 holds: the
//! integer registers, the PC, the privilege mode and the two counters
//! (DESIGN.md G1, G7b). The FP registers and the CSR store come with cards
//! C3 and C4.
//!
//! Sources read: L2 (volume I, "Programmers' Model for Base Integer ISA";
//! volume II, "Machine Counter/Timers").

use vmlab_hv_tcg_ir::native::ScalarType;
use vmlab_hv_tcg_ir::native::regfile::{RegisterFile, Slot};

const fn x(name: &'static str) -> Slot {
    Slot {
        name,
        ty: ScalarType::Bits(64),
    }
}

/// The register file of a block: slot `n` is `xn`. The slot of `x0` exists
/// so that the numbers match, and no block reads or writes it (G3b).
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
}

impl Default for State {
    fn default() -> Self {
        Self {
            x: [0; 32],
            pc: 0x8000_0000,
            privilege: Privilege::Machine,
            cycle: 0,
            instret: 0,
        }
    }
}

impl State {
    /// Count `n` retired instructions.
    pub fn retire(&mut self, n: u64) {
        self.cycle = self.cycle.wrapping_add(n);
        self.instret = self.instret.wrapping_add(n);
    }
}
