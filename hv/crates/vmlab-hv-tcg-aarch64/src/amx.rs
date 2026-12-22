//! AMX of the Apple cores, the matrix instructions of the M1 (phase asahi
//! A5f, card #2974), on a CPU model with `Extensions::AMX`.
//!
//! - **The words.** `0x00201000 | operation << 5 | operand`. Operation 17
//!   takes an immediate: 0 is SET, 1 is CLR. Every other operation takes the
//!   number of a general register, 31 for zero, whose 64 bits say what it
//!   does. The operations 0 to 22 exist. Any other form is undefined, and is
//!   counted by its name (`exec::Unknown::Matrix`).
//! - **The state.** X and Y of 8 registers of 64 bytes each, and Z of 64. A
//!   byte offset into X or Y wraps at 512 bytes. The state exists between
//!   SET, which makes it zero, and CLR. It belongs to the CPU: a kernel that
//!   changes threads saves and loads it with the same loads and stores.
//! - **The registers.** `AMX_STATE_T` has bit 0 set between SET and CLR.
//!   `AMX_CTL_EL1` is the control of the level: bit 63 turns AMX on, bit 62
//!   of the EL2 copy lets a guest at EL1 and EL0 use it, and bit 8 makes a
//!   SET between SET and CLR an exception. At EL2 the `_EL1` name reaches the
//!   EL2 copy and `AMX_CTL_EL12` the one of EL1.
//! - **The exceptions.** Class 0x3f. ISS 3: AMX is off here. ISS 2: SET
//!   between SET and CLR, or CLR outside. ISS 4: any other operation outside.
//!   An undefined form is undefined in each of these states.
//!
//! Sources read:
//! - A1: corsix/amx at `483714bb` (MIT), its pages and its emulation in C,
//!   measured on an M1 Max: the operations and their operands as the M1 has
//!   them. The code here is ours, written from those rules.
//! - A2: the Asahi page "Apple Instructions" for the range of the words, and
//!   m1n1's `cpu_regs.h` (MIT) for the names of the registers.
//! - A3: pull request 872 of aurora-silicon/linux (GPL-2.0, read for its
//!   facts, no code taken): the bits of the control registers, ISS 3, and
//!   the way a kernel changes the state between threads.
//! - A4: Dougall Johnson's notes on AMX (no licence, read for facts).
//! - M: our own program on an M1 (card #2974, `hv/scripts/amx-compare.c`):
//!   ISS 4, ISS 2 for CLR, that an undefined form is undefined in every
//!   state, that a store that faults on its second page writes nothing, and
//!   that FPCR changes no result.
//!
//! Marks: D (ours, no source) for the levels that see the `_EL12` and `_EL2`
//! names, for a SET between SET and CLR with bit 8 clear, which does
//! nothing here, for a write of `AMX_STATE_T`, which is taken as SET or CLR,
//! and for EL2 and EL1 themselves needing the bit that they give EL0.
//! `AMX_CTX_EL1` is a stored register of the machine, and nothing reads it.

use crate::exception::Exception;
use crate::state::State;
use crate::sysreg::{Extensions, encoding};

#[cfg(test)]
mod tests;

/// The bit of `AIDR_EL1` that says that the CPU has AMX (m1n1's
/// `AIDR_EL1_AMX`).
pub const AIDR_AMX: u64 = 1 << 4;

/// The registers of AMX (m1n1's names).
pub const STATE_T: u16 = encoding(3, 4, 15, 1, 3);
pub const CTL_EL1: u16 = encoding(3, 4, 15, 1, 4);
pub const CTL_EL12: u16 = encoding(3, 4, 15, 4, 6);
pub const CTL_EL2: u16 = encoding(3, 4, 15, 4, 7);

/// The bits of the control registers.
pub mod ctl {
    /// AMX is on.
    pub const EN: u64 = 1 << 63;
    /// In the EL2 copy: a guest at EL1 and EL0 may use AMX.
    pub const EN_EL1: u64 = 1 << 62;
    /// A SET between SET and CLR is an exception.
    pub const SET_ONCE: u64 = 1 << 8;
}

/// The reset values of the control registers of EL1 and EL2: what the Asahi
/// page "System Register Dumps" reads under `AMX_CTL_EL12` and `AMX_CTL_EL2`.
const RESET: [u64; 2] = [0, 0x100];

/// The ISS values of an exception of class 0x3f.
pub mod iss {
    /// SET between SET and CLR, or CLR outside.
    pub const TOGGLE: u8 = 2;
    /// AMX is off at this level.
    pub const OFF: u8 = 3;
    /// An operation outside SET and CLR.
    pub const NOT_SET: u8 = 4;
}

/// The bytes of a register, of X, of Y and of Z.
pub const ROW: usize = 64;
const XY: usize = 512;
const Z: usize = 4096;

/// X, Y and Z.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    pub x: [u8; XY],
    pub y: [u8; XY],
    pub z: [u8; Z],
}

impl File {
    fn zero() -> Box<Self> {
        Box::new(Self {
            x: [0; XY],
            y: [0; XY],
            z: [0; Z],
        })
    }
}

/// The state of AMX of one CPU.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Amx {
    /// The control registers of EL1 and of EL2.
    pub ctl: [u64; 2],
    /// The registers between SET and CLR, `None` outside.
    pub file: Option<Box<File>>,
}

impl Default for Amx {
    fn default() -> Self {
        Self {
            ctl: RESET,
            file: None,
        }
    }
}

impl Amx {
    /// The state as words, for a snapshot: the two control registers, and
    /// between SET and CLR the bytes of X, Y and Z.
    pub fn words(&self) -> Vec<u64> {
        let mut words = self.ctl.to_vec();
        if let Some(file) = &self.file {
            for part in [&file.x[..], &file.y, &file.z] {
                words.extend(
                    part.as_chunks::<8>()
                        .0
                        .iter()
                        .map(|b| u64::from_le_bytes(*b)),
                );
            }
        }
        words
    }

    /// The state of `words`. `None`: another count of words.
    pub fn of_words(words: &[u64]) -> Option<Self> {
        let (ctl, rest) = words.split_first_chunk::<2>()?;
        let file = match rest.len() {
            0 => None,
            len if len == (2 * XY + Z) / 8 => {
                let mut file = File::zero();
                let bytes: Vec<u8> = rest.iter().flat_map(|w| w.to_le_bytes()).collect();
                file.x.copy_from_slice(&bytes[..XY]);
                file.y.copy_from_slice(&bytes[XY..2 * XY]);
                file.z.copy_from_slice(&bytes[2 * XY..]);
                Some(file)
            }
            _ => return None,
        };
        Some(Self { ctl: *ctl, file })
    }
}

/// Whether the CPU model of `state` has AMX.
#[inline]
pub fn present(state: &State) -> bool {
    state.system.model.extensions.contains(Extensions::AMX)
}

/// `MRS`, or `MSR` of `write`, of a register of AMX. `None`: the register is
/// none of AMX, or this level has no such name.
pub fn access(state: &mut State, encoding: u16, write: Option<u64>) -> Option<u64> {
    let el = state.context.el;
    if el == 0 || !present(state) {
        return None;
    }
    let at = match encoding {
        STATE_T => {
            match write {
                Some(value) if value & 1 == 0 => state.amx.file = None,
                Some(_) if state.amx.file.is_none() => state.amx.file = Some(File::zero()),
                _ => {}
            }
            return Some(u64::from(state.amx.file.is_some()));
        }
        CTL_EL1 => usize::from(el == 2),
        CTL_EL12 if el == 2 => 0,
        CTL_EL2 if el == 2 => 1,
        _ => return None,
    };
    if let Some(value) = write {
        state.amx.ctl[at] = value;
    }
    Some(state.amx.ctl[at])
}

/// What a word of the range of AMX is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    Set,
    Clr,
    /// A load or a store, the operations 0 to 7, and its register.
    Memory(u8, u8),
    /// An operation on the registers of AMX, and its register.
    Data(u8, u8),
    /// A form that no public text describes, undefined on the M1.
    Undefined,
}

/// Whether `word` is in the range of AMX.
#[inline]
pub fn is(word: u32) -> bool {
    word & !0x3ff == 0x0020_1000
}

/// The form of a word of the range.
pub fn form(word: u32) -> Form {
    let operand = (word & 31) as u8;
    match (word >> 5 & 31) as u8 {
        17 if operand == 0 => Form::Set,
        17 if operand == 1 => Form::Clr,
        17 => Form::Undefined,
        operation @ 0..8 => Form::Memory(operation, operand),
        operation @ 8..23 => Form::Data(operation, operand),
        _ => Form::Undefined,
    }
}

/// Whether the current level may run `form` now: AMX is on, and SET came
/// before what needs it.
pub fn check(state: &State, form: Form) -> Result<(), Exception> {
    let off = |el2| Err(Exception::AppleAmx { iss: iss::OFF, el2 });
    let [el1, el2] = state.amx.ctl;
    let own = if state.host() {
        el2
    } else {
        if el1 & ctl::EN == 0 {
            return off(false);
        }
        if el2 & ctl::EN_EL1 == 0 {
            return off(true);
        }
        el1 | ctl::EN
    };
    if own & ctl::EN == 0 {
        return off(false);
    }
    let iss = match (form, state.amx.file.is_some()) {
        (Form::Set, true) if own & ctl::SET_ONCE != 0 => iss::TOGGLE,
        (Form::Clr, false) => iss::TOGGLE,
        (Form::Memory(..) | Form::Data(..), false) => iss::NOT_SET,
        _ => return Ok(()),
    };
    Err(Exception::AppleAmx { iss, el2: false })
}

/// SET or CLR, which `check` allowed.
pub fn toggle(state: &mut State, set: bool) {
    if !set {
        state.amx.file = None;
    } else if state.amx.file.is_none() {
        state.amx.file = Some(File::zero());
    }
}
