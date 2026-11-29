//! Exceptions and interrupts (DESIGN.md G4, card C4): which mode takes a
//! trap (`medeleg`, `mideleg`), the entry into it, `mret` and `sret`, and
//! which interrupt is taken, as the Sail model makes them for a hart with
//! M, S and U and no H.
//!
//! The four interrupt inputs of G4 (machine software, machine timer,
//! machine external, supervisor external) and the supervisor software
//! input of the platform are levels in `Lines`. At the start of a step the
//! core copies MSIP and MTIP into the stored `mip`; MEIP, SEIP and SSIP of
//! the platform are added at the dispatch, and are not stored, as on the
//! model.
//!
//! Sources read: L1 (sail-riscv at `fc074f99`: `sys_control.sail` for
//! `exception_delegatee`, `getPendingSet`, `findPendingInterrupt`,
//! `trap_handler_inner` and `xtval_exception_value`, `base_insts.sail` for
//! `MRET` and `SRET`, `sys_exceptions.sail` for `tvec_addr` and the `xepc`
//! rules, `step.sail` for the order of a step), L2 (volume II, "Machine
//! Trap Delegation", "Machine Interrupt Registers", "Trap-Return
//! Instructions").

use crate::csr::{self, INTERRUPTS, MEI, MSI, MTI, SEI, SSI, STI, mstatus};
use crate::state::{Privilege, State};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// The exception codes of the hart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Exception {
    FetchMisaligned = 0,
    FetchAccess = 1,
    Illegal = 2,
    Breakpoint = 3,
    LoadMisaligned = 4,
    LoadAccess = 5,
    StoreMisaligned = 6,
    StoreAccess = 7,
    UserCall = 8,
    SupervisorCall = 9,
    MachineCall = 11,
    FetchPage = 12,
    LoadPage = 13,
    StorePage = 15,
}

/// An exception with the value of its `xtval`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trap {
    pub cause: Exception,
    pub tval: u64,
}

impl Trap {
    pub fn new(cause: Exception, tval: u64) -> Self {
        Self { cause, tval }
    }

    /// An Illegal Instruction with the bits of the instruction.
    pub fn illegal(raw: u32) -> Self {
        Self::new(Exception::Illegal, u64::from(raw))
    }
}

/// The interrupt lines of a hart: MSIP, MTIP, MEIP, SEIP and SSIP as bits
/// of `mip`, driven by the devices of the machine (the CLINT and the PLIC,
/// DESIGN.md V2) or a test harness, and the clock that `time` reads
/// (`mtime` of the CLINT, G7a). A device sets a line from its own thread;
/// the core looks at the lines between two blocks.
///
/// The clock is a stored value that a harness sets (`set_time`), or a
/// source that the machine gives once (`set_clock`, card C6): then `time`
/// reads `mtime` of the CLINT at the moment of the read.
#[derive(Default)]
pub struct Lines {
    pending: AtomicU64,
    time: AtomicU64,
    clock: std::sync::OnceLock<Box<dyn Fn() -> u64 + Send + Sync>>,
    /// The replay check of the JIT forms holds `time` at one value over a
    /// checked run and its replay (`hold`), so that both read the same.
    held: std::sync::atomic::AtomicBool,
    held_time: AtomicU64,
}

impl std::fmt::Debug for Lines {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Lines")
            .field("pending", &self.pending)
            .field("time", &self.time())
            .field("clock", &self.clock.get().is_some())
            .finish()
    }
}

impl Lines {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Raise or lower the inputs of `mask` (bits of `mip`) to `level`.
    pub fn set(&self, mask: u64, level: bool) {
        let mask = mask & (MSI | MTI | MEI | SEI | SSI);
        if level {
            self.pending.fetch_or(mask, Ordering::SeqCst);
        } else {
            self.pending.fetch_and(!mask, Ordering::SeqCst);
        }
    }

    /// The inputs that are high.
    pub fn pending(&self) -> u64 {
        self.pending.load(Ordering::SeqCst)
    }

    /// The value that `time` reads.
    pub fn time(&self) -> u64 {
        if self.held.load(Ordering::Relaxed) {
            return self.held_time.load(Ordering::Relaxed);
        }
        match self.clock.get() {
            Some(clock) => clock(),
            None => self.time.load(Ordering::SeqCst),
        }
    }

    /// Hold `time` at its value now (`true`), or let it follow its clock
    /// again (`false`): only the hart's own thread calls this, around a
    /// checked run of the JIT forms and its replay (O2), which must read
    /// one value where the clock of a machine runs on between the two.
    pub(crate) fn hold(&self, on: bool) {
        if on {
            self.held.store(false, Ordering::Relaxed);
            self.held_time.store(self.time(), Ordering::Relaxed);
        }
        self.held.store(on, Ordering::Relaxed);
    }

    /// Read `time` from `clock` from now on, in place of the stored value.
    /// The first source given stays: `false` when one was set before.
    pub fn set_clock(&self, clock: impl Fn() -> u64 + Send + Sync + 'static) -> bool {
        self.clock.set(Box::new(clock)).is_ok()
    }

    pub fn set_time(&self, value: u64) {
        self.time.store(value, Ordering::SeqCst);
    }

    /// The address of these lines, which a block passes to the helper
    /// `helpers::TIME` (G7c), which reads `time` through them: the clock of
    /// `set_clock` when the machine gave one, else the stored value.
    pub(crate) fn clock_address(&self) -> u64 {
        std::ptr::from_ref(self) as u64
    }
}

/// Copy MSIP and MTIP of the lines into the stored `mip`, as the model's
/// `update_mip` does at the start of each step.
pub fn update_mip(state: &mut State, lines: u64) {
    state.csr.mip = (state.csr.mip & !(MSI | MTI)) | (lines & (MSI | MTI));
}

/// The mode that takes the exception `cause` raised at `from`.
pub fn exception_target(state: &State, cause: Exception, from: Privilege) -> Privilege {
    if state.csr.medeleg >> (cause as u8) & 1 == 1 && from != Privilege::Machine {
        Privilege::Supervisor
    } else {
        Privilege::Machine
    }
}

/// The interrupt that is taken now, and the mode that takes it, at the
/// privilege of the hart, with the lines `lines` (the model's
/// `dispatchInterrupt`).
pub fn pending_interrupt(state: &State, lines: u64) -> Option<(u8, Privilege)> {
    let pending = csr::mip_with_platform(state, lines) & state.csr.mie & INTERRUPTS;
    if pending == 0 {
        return None;
    }
    let delegated = state.csr.mideleg;
    let machine = pending & !delegated;
    let supervisor = pending & delegated;
    let privilege = state.privilege;
    let m_enabled = privilege != Privilege::Machine || state.mstatus & mstatus::MIE != 0;
    let s_enabled = privilege == Privilege::User
        || (privilege == Privilege::Supervisor && state.mstatus & mstatus::SIE != 0);
    let (set, target) = if m_enabled && machine != 0 {
        (machine, Privilege::Machine)
    } else if s_enabled && supervisor != 0 {
        (supervisor, Privilege::Supervisor)
    } else {
        return None;
    };
    let code = [MEI, MSI, MTI, SEI, SSI, STI]
        .into_iter()
        .find(|bit| set & bit != 0)?
        .trailing_zeros() as u8;
    Some((code, target))
}

/// Whether a hart that waits in `wfi` wakes: an enabled interrupt is
/// pending, whatever the global enables say (`shouldWakeForInterrupt`).
pub fn wakes(state: &State, lines: u64) -> bool {
    csr::mip_with_platform(state, lines) & state.csr.mie & INTERRUPTS != 0
}

/// Enter the trap of cause `code` (`interrupt` sets the top bit of the
/// cause) in `target`, from the instruction at the PC, with `tval`: the
/// state of the trap, and the PC at the vector.
fn enter(state: &mut State, target: Privilege, interrupt: bool, code: u64, tval: u64) {
    let cause = u64::from(interrupt) << 63 | code;
    let from = state.privilege;
    let pc = state.pc;
    let mut status = state.mstatus;
    let tvec = match target {
        Privilege::Machine => {
            state.csr.mcause = cause;
            status = (status & !mstatus::MPIE) | (status & mstatus::MIE) << 4;
            status &= !mstatus::MIE;
            status = (status & !mstatus::MPP) | (from as u64) << mstatus::MPP_SHIFT;
            state.csr.mtval = tval;
            state.csr.mepc = pc;
            state.csr.mtvec
        }
        Privilege::Supervisor => {
            state.csr.scause = cause;
            status = (status & !mstatus::SPIE) | (status & mstatus::SIE) << 4;
            status &= !mstatus::SIE;
            status = (status & !mstatus::SPP) | u64::from(from == Privilege::Supervisor) << 8;
            state.csr.stval = tval;
            state.csr.sepc = pc;
            state.csr.stvec
        }
        Privilege::User => unreachable!("no trap is taken in U-mode"),
    };
    state.mstatus = status;
    state.privilege = target;
    let base = tvec & !3;
    state.pc = if tvec & 3 == 1 && interrupt {
        base.wrapping_add(code << 2)
    } else {
        base
    };
}

/// Take the exception `trap` of the instruction at the PC.
pub fn take_exception(state: &mut State, trap: Trap) {
    let target = exception_target(state, trap.cause, state.privilege);
    // Every exception writes its value to `xtval` (`xtval_nonzero` of
    // `rv64-3b.json`) except the environment calls, which write zero.
    let tval = match trap.cause {
        Exception::UserCall | Exception::SupervisorCall | Exception::MachineCall => 0,
        _ => trap.tval,
    };
    enter(state, target, false, u64::from(trap.cause as u8), tval);
}

/// Take the interrupt `code` in `target`, before the instruction at the PC.
pub fn take_interrupt(state: &mut State, code: u8, target: Privilege) {
    enter(state, target, true, u64::from(code), 0);
}

/// The environment call of the hart's privilege.
pub fn ecall(privilege: Privilege) -> Exception {
    match privilege {
        Privilege::User => Exception::UserCall,
        Privilege::Supervisor => Exception::SupervisorCall,
        Privilege::Machine => Exception::MachineCall,
    }
}

/// `mret`: `false`, and no change, when the privilege may not run it.
pub fn mret(state: &mut State) -> bool {
    if state.privilege != Privilege::Machine {
        return false;
    }
    let mut status = state.mstatus;
    let target = match (status & mstatus::MPP) >> mstatus::MPP_SHIFT {
        0 => Privilege::User,
        1 => Privilege::Supervisor,
        _ => Privilege::Machine,
    };
    status = (status & !mstatus::MIE) | (status & mstatus::MPIE) >> 4;
    status |= mstatus::MPIE;
    status &= !mstatus::MPP;
    if target != Privilege::Machine {
        status &= !mstatus::MPRV;
    }
    state.mstatus = status;
    state.privilege = target;
    state.pc = state.csr.mepc & !1;
    true
}

/// `sret`: `false`, and no change, when the privilege may not run it
/// (U-mode, or S-mode under TSR).
pub fn sret(state: &mut State) -> bool {
    match state.privilege {
        Privilege::User => return false,
        Privilege::Supervisor if state.mstatus & mstatus::TSR != 0 => return false,
        _ => {}
    }
    let mut status = state.mstatus;
    let target = if status & mstatus::SPP != 0 {
        Privilege::Supervisor
    } else {
        Privilege::User
    };
    status &= !mstatus::SPP;
    status = (status & !mstatus::SIE) | (status & mstatus::SPIE) >> 4;
    status |= mstatus::SPIE;
    // The new mode is never M.
    status &= !mstatus::MPRV;
    state.mstatus = status;
    state.privilege = target;
    state.pc = state.csr.sepc & !1;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(privilege: Privilege) -> State {
        State {
            privilege,
            pc: 0x8000_1000,
            ..State::default()
        }
    }

    #[test]
    fn an_exception_from_m_stays_in_m_whatever_medeleg_says() {
        let mut s = state(Privilege::Machine);
        s.csr.medeleg = 0xb3ff;
        s.csr.mtvec = 0x8000_0100;
        take_exception(&mut s, Trap::illegal(0x1234));
        assert_eq!(s.privilege, Privilege::Machine);
        assert_eq!(
            (s.csr.mcause, s.csr.mtval, s.csr.mepc),
            (2, 0x1234, 0x8000_1000)
        );
        assert_eq!(s.pc, 0x8000_0100);
        assert_eq!(s.mstatus & mstatus::MPP, 3 << 11);
    }

    #[test]
    fn a_delegated_exception_from_u_enters_s() {
        let mut s = state(Privilege::User);
        s.csr.medeleg = 1 << 8;
        s.csr.stvec = 0x8000_0201;
        s.mstatus |= mstatus::SIE;
        take_exception(&mut s, Trap::new(Exception::UserCall, 99));
        assert_eq!(s.privilege, Privilege::Supervisor);
        assert_eq!((s.csr.scause, s.csr.stval), (8, 0));
        // An exception goes to the base, also in vectored mode.
        assert_eq!(s.pc, 0x8000_0200);
        assert_eq!(
            s.mstatus & (mstatus::SIE | mstatus::SPIE | mstatus::SPP),
            mstatus::SPIE
        );
    }

    #[test]
    fn a_vectored_interrupt_goes_to_its_slot() {
        let mut s = state(Privilege::Supervisor);
        s.csr.mie = MTI;
        s.csr.mtvec = 0x8000_0001;
        update_mip(&mut s, MTI);
        let (code, target) = pending_interrupt(&s, MTI).unwrap();
        assert_eq!((code, target), (7, Privilege::Machine));
        take_interrupt(&mut s, code, target);
        assert_eq!(s.pc, 0x8000_001c);
        assert_eq!(s.csr.mcause, 1 << 63 | 7);
    }

    #[test]
    fn priority_and_masking() {
        let mut s = state(Privilege::Machine);
        s.csr.mie = INTERRUPTS;
        s.csr.mip = STI | SSI;
        // M-mode with MIE clear takes nothing; the S interrupts are not
        // taken in M-mode at all.
        assert_eq!(pending_interrupt(&s, MEI), None);
        s.mstatus |= mstatus::MIE;
        assert_eq!(
            pending_interrupt(&s, MEI | MTI),
            Some((11, Privilege::Machine))
        );
        s.privilege = Privilege::User;
        s.csr.mideleg = SSI | STI;
        assert_eq!(pending_interrupt(&s, 0), Some((1, Privilege::Supervisor)));
        assert!(wakes(&s, 0));
    }

    #[test]
    fn returns() {
        let mut s = state(Privilege::Machine);
        s.mstatus |= mstatus::MPIE | 1 << 11 | mstatus::MPRV;
        s.csr.mepc = 0x8000_0042;
        assert!(mret(&mut s));
        assert_eq!(s.privilege, Privilege::Supervisor);
        assert_eq!(s.pc, 0x8000_0042);
        assert_eq!(
            s.mstatus & (mstatus::MIE | mstatus::MPIE | mstatus::MPP | mstatus::MPRV),
            mstatus::MIE | mstatus::MPIE
        );
        s.mstatus |= mstatus::TSR;
        assert!(!sret(&mut s));
        assert!(!mret(&mut s));
    }
}
