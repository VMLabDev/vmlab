//! The replay check of the JIT forms (DESIGN.md O2, 3e:K3), behind the
//! switch `VMLAB_HV_JIT_CHECK` (or `Cpu::set_jit_check`): the first runs of
//! every compiled block run that block alone, every memory access of it
//! through the thunk and written to a log (`Logged`), and the interpreter of
//! the block form then runs the same block from the same registers, the
//! same TLBs and the same reservation over that log (`Replay`). The two must
//! leave through the same exit with the same registers, the same PC, the
//! same exception and the same writes, in their order. A difference stops
//! the hart: it is a defect of the JIT forms.
//!
//! The replay reads what the run read, so it holds on a machine whose
//! devices answer each read once, and it is made where the code of a real
//! boot runs, which no random stream reaches.
//!
//! Sources read: none. This file holds no instruction semantics.

use super::{LoweredNext, Reservation, Translated, interpret};
use crate::mmu::Mmu;
use crate::state::{SLOTS, State};
use crate::trap::Trap;
use vmlab_hv_tcg::Memory;

/// The runs of each compiled block that the check replays.
pub(super) const CHECK_RUNS: u32 = 2;

/// Whether `VMLAB_HV_JIT_CHECK` turns the check on.
pub(super) fn on_from_environment() -> bool {
    matches!(
        std::env::var("VMLAB_HV_JIT_CHECK").as_deref(),
        Ok("1" | "on" | "true")
    )
}

/// One call of the memory that a checked run made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Event {
    Read {
        address: u64,
        bytes: Option<Vec<u8>>,
    },
    Write {
        address: u64,
        bytes: Vec<u8>,
        done: bool,
    },
}

/// The memory of a checked run: the memory of the hart, each call written
/// to the log.
pub(super) struct Logged<'a, M> {
    pub memory: &'a mut M,
    pub log: &'a mut Vec<Event>,
}

impl<M: Memory> Memory for Logged<'_, M> {
    fn read(&mut self, address: u64, bytes: &mut [u8]) -> vmlab_hv_tcg::Result<()> {
        let result = self.memory.read(address, bytes);
        self.log.push(Event::Read {
            address,
            bytes: result.is_ok().then(|| bytes.to_vec()),
        });
        result
    }

    fn write(&mut self, address: u64, bytes: &[u8]) -> vmlab_hv_tcg::Result<()> {
        let result = self.memory.write(address, bytes);
        self.log.push(Event::Write {
            address,
            bytes: bytes.to_vec(),
            done: result.is_ok(),
        });
        result
    }

    fn generation(&self) -> u64 {
        self.memory.generation()
    }

    fn reservation_generation(&self, address: u64, len: usize) -> u64 {
        // Not in the log: it moves only the write generation that a held
        // reservation keeps, which the check does not compare.
        self.memory.reservation_generation(address, len)
    }

    fn load_reserved(&mut self, address: u64, bytes: &mut [u8]) -> vmlab_hv_tcg::Result<u64> {
        self.memory.load_reserved(address, bytes)
    }

    fn store_conditional(
        &mut self,
        address: u64,
        bytes: &[u8],
        generation: u64,
    ) -> vmlab_hv_tcg::Result<bool> {
        self.memory.store_conditional(address, bytes, generation)
    }

    fn transaction_lock(&self) -> Option<std::sync::Arc<parking_lot::ReentrantMutex<()>>> {
        self.memory.transaction_lock()
    }
}

/// The memory of a replay: every read answers what the log holds for it, in
/// order, and the writes are kept.
struct Replay<'a> {
    log: &'a [Event],
    at: usize,
    writes: Vec<Event>,
    /// The first call that the log did not hold.
    wrong: Option<String>,
}

impl Replay<'_> {
    fn next_read(&mut self, address: u64, len: usize) -> Option<Vec<u8>> {
        while let Some(event) = self.log.get(self.at) {
            self.at += 1;
            match event {
                Event::Read {
                    address: logged,
                    bytes,
                } => {
                    if *logged != address || bytes.as_ref().is_some_and(|b| b.len() != len) {
                        self.wrong.get_or_insert(format!(
                            "a read of {len} bytes at {address:#x} where the run read {event:x?}"
                        ));
                        return None;
                    }
                    return bytes.clone();
                }
                Event::Write { .. } => continue,
            }
        }
        self.wrong
            .get_or_insert(format!("a read of {len} bytes at {address:#x} past the log"));
        None
    }
}

impl Memory for Replay<'_> {
    fn read(&mut self, address: u64, bytes: &mut [u8]) -> vmlab_hv_tcg::Result<()> {
        match self.next_read(address, bytes.len()) {
            Some(read) => {
                bytes.copy_from_slice(&read);
                Ok(())
            }
            None => Err(vmlab_hv_tcg::Error::Memory(address)),
        }
    }

    fn write(&mut self, address: u64, bytes: &[u8]) -> vmlab_hv_tcg::Result<()> {
        // The result of the write that the run made in this place.
        let done = self
            .log
            .iter()
            .filter(|event| matches!(event, Event::Write { .. }))
            .nth(self.writes.len())
            .is_some_and(|event| matches!(event, Event::Write { done: true, .. }));
        self.writes.push(Event::Write {
            address,
            bytes: bytes.to_vec(),
            done,
        });
        if done {
            Ok(())
        } else {
            Err(vmlab_hv_tcg::Error::Memory(address))
        }
    }

    fn generation(&self) -> u64 {
        0
    }

    fn load_reserved(&mut self, address: u64, _: &mut [u8]) -> vmlab_hv_tcg::Result<u64> {
        Err(vmlab_hv_tcg::Error::Memory(address))
    }

    fn store_conditional(&mut self, address: u64, _: &[u8], _: u64) -> vmlab_hv_tcg::Result<bool> {
        Err(vmlab_hv_tcg::Error::Memory(address))
    }

    fn transaction_lock(&self) -> Option<std::sync::Arc<parking_lot::ReentrantMutex<()>>> {
        None
    }
}

/// What the compiled run of a checked block left: the registers and the PC
/// after the exit (`state`), the exit, and the exception of a refused
/// access.
pub(super) struct Ran<'a> {
    pub state: &'a State,
    pub exit: usize,
    pub failed: Option<Trap>,
}

/// Replay the block `owner` on the interpreter from `before`, `mmu` and
/// `reservation` over `log`, and compare it with `ran`. `Err` names every
/// difference.
pub(super) fn replay(
    owner: &Translated,
    before: State,
    mut mmu: Mmu,
    mut reservation: Option<Reservation>,
    log: &[Event],
    ran: &Ran,
) -> Result<(), String> {
    let mut memory = Replay {
        log,
        at: 0,
        writes: Vec::new(),
        wrong: None,
    };
    let mut state = before;
    let mut frame = Vec::new();
    let mut pending = None;
    let exit = interpret(
        owner,
        &mut frame,
        &state,
        &mut memory,
        &mut mmu,
        &mut reservation,
        &mut pending,
    );
    let lowered = &owner.exits[exit];
    for (register, place) in &lowered.writes {
        state.set_slot(usize::from(*register), place.read(&frame) as u64);
    }
    state.pc = match &lowered.next {
        LoweredNext::Pc(place) => place.read(&frame) as u64,
        LoweredNext::Stop { pc, .. } => *pc,
    };
    let mut found = Vec::new();
    if let Some(wrong) = memory.wrong {
        found.push(wrong);
    }
    if exit != ran.exit {
        found.push(format!(
            "exit: compiled {}, interpreted {exit}",
            ran.exit
        ));
    }
    if state.pc != ran.state.pc {
        found.push(format!(
            "pc: compiled {:#x}, interpreted {:#x}",
            ran.state.pc, state.pc
        ));
    }
    for slot in 1..SLOTS {
        let (compiled, interpreted) = (ran.state.slot(slot), state.slot(slot));
        if compiled != interpreted {
            found.push(format!(
                "slot {slot}: compiled {compiled:#x}, interpreted {interpreted:#x}"
            ));
        }
    }
    if pending != ran.failed {
        found.push(format!(
            "exception: compiled {:?}, interpreted {pending:?}",
            ran.failed
        ));
    }
    let written: Vec<&Event> = log
        .iter()
        .filter(|event| matches!(event, Event::Write { .. }))
        .collect();
    if written.len() != memory.writes.len() || written.iter().zip(&memory.writes).any(|(a, b)| *a != b) {
        found.push(format!(
            "writes: compiled {written:x?}, interpreted {:x?}",
            memory.writes
        ));
    }
    if found.is_empty() {
        Ok(())
    } else {
        Err(found.join("\n"))
    }
}
