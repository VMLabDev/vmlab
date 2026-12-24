//! The system registers that a block reads inside itself (card #3123,
//! G821): an `MRS` whose value is a word of the state, or follows from the
//! context of the block, and which nothing can trap there. The interpreter
//! reads the word through an ordered helper (`READ_WORD`), and compiled
//! code loads it from the state in place (`Word::place`). K3 compares the
//! two.
//!
//! [`source`] says for an encoding and a context where the value comes
//! from, or that the loop answers. The context names every condition that
//! it uses: the level, PSTATE.SP, a guest under EL2, and SPRR and GXF being
//! on. A write of such a condition ends its block and refreshes the
//! context. So does every write of a register here but the two that stay in
//! a block, `MSR DAIFSet` and the `MSR` of a register of [`target`], which
//! run at their place of the block.
//!
//! What stays with the loop and the thunk: `ISR_EL1`, the counters and the
//! timers, each register that a control bit gates at EL0, each one that a
//! bit of EL2 can trap in a guest (`sysreg::hyp_trappable`), each one that
//! only some models have, but for those of EL2 at EL2 and those of SPRR and
//! GXF, and the registers of the machine.
//!
//! Sources read: none beside those of `sysreg` and `gxf`, whose rules this
//! follows. No Arm text and no QEMU source (X1, X2).

use crate::gxf::{self, Gxf};
use crate::state::{Context, State, slot};
use crate::sysreg::{self, Kind, Special, System};
use std::mem::offset_of;
use vmlab_hv_tcg_ir::native::{Effects, Helper, HelperFn};

/// Where the value of an `MRS` comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// A word of the state.
    Word(Word),
    /// A register slot of the block.
    Slot(usize),
    /// The context gives it.
    Constant(u64),
}

/// A word of the state that is no register slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Word {
    /// The stored word of a row of `sysreg::ROWS`.
    Row(usize),
    /// PSTATE.DAIF, as an `MRS` gives it.
    Daif,
    /// The level runs guarded.
    Guarded,
    /// A register of SPRR and GXF.
    Gxf(gxf::Word),
}

/// Where compiled code finds a word: `offset` bytes from the register slots
/// of the state, `bytes` (1 or 8) of it, shifted left by `shift`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub offset: i32,
    pub bytes: u8,
    pub shift: u8,
}

/// The offset of a field of the state from its register slots.
const fn from_slots(offset: usize) -> i32 {
    offset as i32 - offset_of!(State, slots) as i32
}

/// The place of PSTATE.DAIF, a byte.
pub const DAIF: i32 = from_slots(offset_of!(State, daif));

impl Word {
    /// The number that names the word as the argument of `READ_WORD`.
    pub fn id(self) -> u64 {
        match self {
            Self::Row(row) => row as u64,
            Self::Daif => sysreg::COUNT as u64,
            Self::Guarded => sysreg::COUNT as u64 + 1,
            Self::Gxf(word) => sysreg::COUNT as u64 + 2 + word.index() as u64,
        }
    }

    /// The word that `id` names.
    pub fn of_id(id: u64) -> Option<Self> {
        let id = usize::try_from(id).ok()?;
        Some(match id.checked_sub(sysreg::COUNT) {
            None => Self::Row(id),
            Some(0) => Self::Daif,
            Some(1) => Self::Guarded,
            Some(n) => Self::Gxf(gxf::Word::of_index(n - 2)?),
        })
    }

    /// The value of the word in `state`.
    pub fn read(self, state: &State) -> u64 {
        match self {
            Self::Row(row) => state.system.regs[row],
            Self::Daif => u64::from(state.daif) << 6,
            Self::Guarded => state.gxf.guarded.into(),
            Self::Gxf(word) => state.gxf.word(word),
        }
    }

    /// Where the word is in a `State`.
    pub fn place(self) -> Place {
        let word = |offset: usize| Place {
            offset: from_slots(offset),
            bytes: 8,
            shift: 0,
        };
        match self {
            Self::Row(row) => word(offset_of!(State, system) + offset_of!(System, regs) + 8 * row),
            Self::Daif => Place {
                offset: DAIF,
                bytes: 1,
                shift: 6,
            },
            Self::Guarded => Place {
                offset: from_slots(offset_of!(State, gxf) + offset_of!(Gxf, guarded)),
                bytes: 1,
                shift: 0,
            },
            Self::Gxf(at) => word(offset_of!(State, gxf) + at.offset()),
        }
    }
}

/// Where an `MRS` of `encoding` in a block of `context` gets its value.
/// `None`: the loop or the thunk runs it, and gives it its trap where it
/// has one.
pub fn source(encoding: u16, context: Context) -> Option<Source> {
    // The core answers for SPRR and GXF before anything can trap the
    // access, as `Cpu::register` does.
    if gxf::owns(encoding) {
        return gxf::source(encoding, context);
    }
    if context.guest && sysreg::hyp_trappable(encoding) {
        return None;
    }
    let row = sysreg::find(encoding)?;
    if let Some(target) = sysreg::reads_stored(row, context.el) {
        return Some(Source::Word(Word::Row(target)));
    }
    // PSTATE and the stack pointers above EL0. At EL0 the names are
    // undefined, and DAIF asks SCTLR.UMA.
    if context.el == 0 {
        return None;
    }
    match sysreg::ROWS[row].kind {
        Kind::Special(Special::Daif) => Some(Source::Word(Word::Daif)),
        Kind::Special(Special::CurrentEl) => Some(Source::Constant(u64::from(context.el) << 2)),
        Kind::Special(Special::SpSel) => Some(Source::Constant(context.sp_sel.into())),
        // SP_EL0 is no register of its own while it is the stack pointer.
        Kind::Special(Special::SpEl0) if context.sp_sel => Some(Source::Slot(slot::SP_EL0)),
        Kind::Special(Special::SpEl1) if context.el == 2 => Some(Source::Slot(slot::SP_EL1)),
        _ => None,
    }
}

/// The registers whose `MSR` is a store of the word and nothing else (card
/// #3123, G825): the thread pointers, and what an exception saves. No
/// translation, no context of a block and no interrupt follows from one.
const PLAIN: [&str; 12] = [
    "TPIDR_EL0",
    "TPIDRRO_EL0",
    "TPIDR_EL1",
    "TPIDR_EL2",
    "ELR_EL1",
    "ELR_EL2",
    "SPSR_EL1",
    "SPSR_EL2",
    "ESR_EL1",
    "ESR_EL2",
    "FAR_EL1",
    "FAR_EL2",
];

/// The rows of `PLAIN`, as the bits of their indexes.
const PLAIN_ROWS: [u64; sysreg::COUNT.div_ceil(64)] = {
    let mut rows = [0; sysreg::COUNT.div_ceil(64)];
    let mut at = 0;
    while at < PLAIN.len() {
        let row = sysreg::index(PLAIN[at]);
        rows[row / 64] |= 1 << (row % 64);
        at += 1;
    }
    rows
};

/// Where an `MSR` of `encoding` in a block of `context` stores its value,
/// and the bits of the word that it changes: a register slot or the word of
/// a row. `None`: the loop or the thunk runs it, and gives it its trap where
/// it has one.
pub fn target(encoding: u16, context: Context) -> Option<(Source, u64)> {
    if context.guest && sysreg::hyp_trappable(encoding) {
        return None;
    }
    let name = sysreg::find(encoding)?;
    // SP_EL0 is no register of its own while it is the stack pointer.
    if matches!(sysreg::ROWS[name].kind, Kind::Special(Special::SpEl0)) {
        return (context.el != 0 && context.sp_sel)
            .then_some((Source::Slot(slot::SP_EL0), u64::MAX));
    }
    let row = sysreg::writes_stored(name, context.el)?;
    let plain = PLAIN_ROWS[row / 64] >> (row % 64) & 1 != 0;
    let info = &sysreg::ROWS[row];
    (plain && info.hook.is_none()).then_some((Source::Word(Word::Row(row)), info.mask))
}

fn write_word(context: &mut dyn std::any::Any, args: &[u128], results: &mut [u128]) {
    let state = context
        .downcast_mut::<State>()
        .expect("the context of an aarch64 helper is the state");
    state.system.regs[args[0] as usize] = args[1] as u64;
    results.fill(0);
}

/// The ordered helper that stores its second argument in the row that the
/// first one names (`Word::id`). Its result is unused.
pub static WRITE_ROW: Helper = Helper {
    name: "sysreg_write_row",
    args: 2,
    results: 1,
    effects: Effects::WRITES_STATE,
    function: HelperFn::Ordered(write_word),
};

fn read_word(context: &mut dyn std::any::Any, args: &[u128], results: &mut [u128]) {
    let state = context
        .downcast_mut::<State>()
        .expect("the context of an aarch64 helper is the state");
    let word = Word::of_id(args[0] as u64).expect("a lifter names a word by its id");
    results[0] = word.read(state).into();
}

fn mask_interrupts(context: &mut dyn std::any::Any, args: &[u128], results: &mut [u128]) {
    let state = context
        .downcast_mut::<State>()
        .expect("the context of an aarch64 helper is the state");
    state.daif |= args[0] as u8 & 15;
    results.fill(0);
}

/// The ordered helper of `MSR DAIFSet, #imm` above EL0 (card #3123, G823):
/// it sets the bits of its argument in PSTATE.DAIF. No interrupt becomes due
/// by it, and no part of the context of a block changes. Its result is
/// unused.
pub static MASK_INTERRUPTS: Helper = Helper {
    name: "pstate_daif_set",
    args: 1,
    results: 1,
    effects: Effects::READS_STATE.union(Effects::WRITES_STATE),
    function: HelperFn::Ordered(mask_interrupts),
};

/// The ordered helper that reads the word that its argument names. A
/// register that a guest reads often, as TPIDR_EL1 for every per-CPU
/// variable of a kernel, then does not end its block.
pub static READ_WORD: Helper = Helper {
    name: "sysreg_read_word",
    args: 1,
    results: 1,
    effects: Effects::READS_STATE,
    function: HelperFn::Ordered(read_word),
};
