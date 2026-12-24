//! What a guest asks of the CPU outside a block, by name (phase macos-m1,
//! card #3123, stop G820): each `MRS`, `MSR` and `DC ZVA` that ended its
//! block, with the exception level, and whether the thunk of compiled code
//! ran it or the loop. Those are the registers whose access is worth a form
//! in compiled code. The owner of a CPU turns the counts on
//! (`Cpu::count_registers`). While they are off, a block that ends so looks
//! at one pointer more.
//!
//! Sources read: none.

use crate::lift::builder::{PstateField, Trap};
use crate::state::State;
use crate::sysreg;
use std::collections::HashMap;

/// `DC ZVA` as `Trap::Sys` names it: op1 3, CRn 7, CRm 4, op2 1.
pub const DC_ZVA: u16 = 3 << 11 | 7 << 7 | 4 << 3 | 1;

/// What was asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum What {
    Read(u16),
    /// `clears`: the write took away a mask of an interrupt (DAIF).
    Write {
        encoding: u16,
        clears: bool,
    },
    Pstate {
        field: PstateField,
        immediate: u8,
    },
    ZeroBlock,
}

impl What {
    /// What `trap` asks, before it runs in `state`. `None`: another kind.
    pub fn of(trap: &Trap, state: &State) -> Option<Self> {
        Some(match *trap {
            Trap::Mrs { encoding, .. } => Self::Read(encoding),
            Trap::Msr { encoding, rt } => {
                let value = if rt == 31 { 0 } else { state.x(rt.into()) };
                let masks = (value >> 6) as u8 & 15;
                Self::Write {
                    encoding,
                    clears: encoding == DAIF && state.daif & !masks != 0,
                }
            }
            Trap::MsrPstate { field, immediate } => Self::Pstate { field, immediate },
            Trap::Sys {
                encoding: DC_ZVA,
                read: false,
                ..
            } => Self::ZeroBlock,
            _ => return None,
        })
    }
}

impl std::fmt::Display for What {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {
            Self::Read(encoding) => write!(f, "MRS {}", sysreg::name(encoding)),
            Self::Write { encoding, clears } => {
                let opens = if clears { " that unmasks" } else { "" };
                write!(f, "MSR {}{opens}", sysreg::name(encoding))
            }
            Self::Pstate { field, immediate } => write!(f, "MSR {field:?} #{immediate}"),
            Self::ZeroBlock => f.write_str("DC ZVA"),
        }
    }
}

const DAIF: u16 = sysreg::encoding(3, 3, 4, 2, 1);

/// The counts of a CPU.
#[derive(Clone, Debug, Default)]
pub struct Asked {
    /// By what and the level: what the thunk ran, and what the loop ran.
    counts: HashMap<(What, u8), [u64; 2]>,
}

impl Asked {
    /// Count `what` at the level `el`, which the loop ran or the thunk.
    pub fn add(&mut self, what: What, el: u8, by_loop: bool) {
        self.counts.entry((what, el)).or_default()[usize::from(by_loop)] += 1;
    }

    /// The counts, the largest first: what, the level, by the thunk, by the
    /// loop.
    pub fn sorted(&self) -> Vec<(What, u8, u64, u64)> {
        let mut list: Vec<_> = self
            .counts
            .iter()
            .map(|(&(what, el), &[thunk, by_loop])| (what, el, thunk, by_loop))
            .collect();
        list.sort_by_key(|&(what, el, thunk, by_loop)| {
            (std::cmp::Reverse(thunk + by_loop), what.to_string(), el)
        });
        list
    }
}
