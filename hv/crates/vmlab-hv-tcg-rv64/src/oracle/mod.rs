//! The tools of the instruction lockstep against the Sail model (DESIGN.md
//! O1): this core behind the `StepCpu` seam of `vmlab-hv-lockstep`, the
//! stream generator, and the committed regression corpus that the merge bar
//! replays without the oracle library.
//!
//! Sources read: none. This file holds no instruction semantics.

pub mod corpus;
pub mod stream;

use crate::exec::Cpu;
use crate::state::{FCSR, FFLAGS, FRM, MCYCLE, MINSTRET, MSTATUS, Privilege, State};
use std::collections::BTreeMap;
use vmlab_hv_lockstep::{CpuError, Memory, MemoryWrite, StepCpu};
use vmlab_hv_tcg::CodeStamp;

/// The CSRs that a lockstep of card C1 compares: the two counters, which the
/// core keeps. The CSR store comes with card C4.
pub const COMPARED_CSRS: &[u16] = &[MCYCLE, MINSTRET];

/// The CSRs that a lockstep of the FP group (card C3) compares: the
/// counters, the three views of `fcsr`, and `mstatus` for FS and SD (R7).
pub const FP_CSRS: &[u16] = &[FFLAGS, FRM, FCSR, MSTATUS, MCYCLE, MINSTRET];

/// The memory of a lockstep run under this core: the lockstep's own memory,
/// which records the ordered physical writes, with the write generations
/// that the code stamps need.
pub struct OracleMemory {
    memory: Memory,
    identity: u64,
    generation: u64,
    pages: BTreeMap<u64, u64>,
}

impl OracleMemory {
    pub fn new(mut memory: Memory) -> Self {
        memory.take_writes();
        Self {
            memory,
            identity: vmlab_hv_tcg::next_identity(),
            generation: 0,
            pages: BTreeMap::new(),
        }
    }

    pub fn inner(&self) -> &Memory {
        &self.memory
    }
}

fn refused(error: CpuError) -> vmlab_hv_tcg::Error {
    vmlab_hv_tcg::Error::Type(error.0)
}

impl vmlab_hv_tcg::Memory for OracleMemory {
    fn read(&mut self, address: u64, bytes: &mut [u8]) -> vmlab_hv_tcg::Result<()> {
        bytes.copy_from_slice(
            self.memory
                .read(address, bytes.len())
                .map_err(|_| vmlab_hv_tcg::Error::Memory(address))?,
        );
        Ok(())
    }

    fn write(&mut self, address: u64, bytes: &[u8]) -> vmlab_hv_tcg::Result<()> {
        self.memory
            .read(address, bytes.len())
            .map_err(|_| vmlab_hv_tcg::Error::Memory(address))?;
        self.memory.write(address, bytes).map_err(refused)?;
        self.generation += 1;
        if let Some(last) = address.checked_add(bytes.len() as u64 - 1) {
            for page in address / 4096..=last / 4096 {
                self.pages.insert(page, self.generation);
            }
        }
        Ok(())
    }

    fn generation(&self) -> u64 {
        self.generation
    }

    fn code_stamp(&self, address: u64, len: usize) -> Option<CodeStamp> {
        self.memory.read(address, len).ok()?;
        let first_page = address / 4096;
        let last_page = address.checked_add(len.checked_sub(1)? as u64)? / 4096;
        Some(CodeStamp {
            identity: self.identity,
            mapping: self.memory.base,
            first_page,
            last_page,
            generation: (first_page..=last_page)
                .map(|page| self.pages.get(&page).copied().unwrap_or(0))
                .max()?,
        })
    }

    fn load_reserved(&mut self, address: u64, bytes: &mut [u8]) -> vmlab_hv_tcg::Result<u64> {
        self.read(address, bytes)?;
        Ok(self.generation)
    }

    fn store_conditional(
        &mut self,
        address: u64,
        bytes: &[u8],
        generation: u64,
    ) -> vmlab_hv_tcg::Result<bool> {
        if generation != self.generation {
            return Ok(false);
        }
        self.write(address, bytes)?;
        Ok(true)
    }

    fn transaction_lock(&self) -> Option<std::sync::Arc<parking_lot::ReentrantMutex<()>>> {
        None
    }
}

/// This core behind the `StepCpu` seam: the left side of a lockstep. Its
/// state holds the CSRs that the state of its last reset names.
pub struct Rv64 {
    cpu: Cpu<OracleMemory>,
    csrs: Vec<u16>,
}

impl Rv64 {
    pub fn new(memory: Memory) -> Self {
        Self {
            cpu: Cpu::new(OracleMemory::new(memory)),
            csrs: COMPARED_CSRS.to_vec(),
        }
    }

    pub fn cpu(&self) -> &Cpu<OracleMemory> {
        &self.cpu
    }
}

/// The lockstep state of a core state, with every CSR of `FP_CSRS`.
pub fn to_lockstep(state: &State) -> vmlab_hv_lockstep::State {
    vmlab_hv_lockstep::State {
        gpr: state.x,
        fpr: state.f,
        pc: state.pc,
        privilege: state.privilege as u8,
        virtualized: false,
        csrs: [
            (FFLAGS, state.fcsr & 0x1f),
            (FRM, state.fcsr >> 5 & 7),
            (FCSR, state.fcsr),
            (MSTATUS, state.mstatus),
            (MCYCLE, state.cycle),
            (MINSTRET, state.instret),
        ]
        .into_iter()
        .collect(),
    }
}

/// The core state that the lockstep state `state` names: its FP CSRs as the
/// model writes them, in the order of their numbers, so `fcsr` wins over
/// `fflags` and `frm`; `mstatus` as given, which the stream gives legal, and
/// at its reset value where `state` does not name it.
fn from_lockstep(state: &vmlab_hv_lockstep::State) -> State {
    let csr = |id: u16| state.csrs.get(&id).copied();
    let mut fcsr = 0;
    if let Some(flags) = csr(FFLAGS) {
        fcsr = (fcsr & 0xe0) | (flags & 0x1f);
    }
    if let Some(mode) = csr(FRM) {
        fcsr = (fcsr & 0x1f) | (mode & 7) << 5;
    }
    if let Some(value) = csr(FCSR) {
        fcsr = value & 0xff;
    }
    State {
        x: state.gpr,
        pc: state.pc,
        privilege: Privilege::Machine,
        cycle: csr(MCYCLE).unwrap_or(0),
        instret: csr(MINSTRET).unwrap_or(0),
        f: state.fpr,
        fcsr,
        mstatus: csr(MSTATUS).unwrap_or(crate::state::MSTATUS_RESET),
    }
}

impl StepCpu for Rv64 {
    fn reset(&mut self, state: &vmlab_hv_lockstep::State, memory: &Memory) -> Result<(), CpuError> {
        if state.privilege != 3 || state.virtualized {
            return Err(CpuError("the core of C1 runs in M-mode only".into()));
        }
        if let Some(csr) = state.csrs.keys().find(|csr| !FP_CSRS.contains(csr)) {
            return Err(CpuError(format!("the core does not hold CSR {csr:#x}")));
        }
        self.cpu = Cpu::new(OracleMemory::new(memory.clone()));
        self.cpu.state = from_lockstep(state);
        self.csrs = state.csrs.keys().copied().collect();
        Ok(())
    }

    fn state(&mut self) -> Result<vmlab_hv_lockstep::State, CpuError> {
        let mut state = to_lockstep(&self.cpu.state);
        state.csrs.retain(|csr, _| self.csrs.contains(csr));
        Ok(state)
    }

    fn memory(&self) -> &Memory {
        self.cpu.memory.inner()
    }

    fn step(&mut self) -> Result<Vec<MemoryWrite>, CpuError> {
        match self.cpu.step() {
            Ok(None) => Ok(self.cpu.memory.memory.take_writes()),
            Ok(Some(stop)) => Err(CpuError(format!(
                "the core stops at {:#x}: {stop:?}",
                self.cpu.state.pc
            ))),
            Err(fault) => Err(CpuError(fault.to_string())),
        }
    }
}

/// A CPU of the lockstep whose state holds only the CSRs that the initial
/// state of the run names: the Sail adapter reports a fixed set, and this
/// core the set of `FP_CSRS`.
pub struct Compared<C> {
    pub inner: C,
    csrs: Vec<u16>,
}

impl<C> Compared<C> {
    pub fn new(inner: C) -> Self {
        Self {
            inner,
            csrs: COMPARED_CSRS.to_vec(),
        }
    }
}

impl<C: StepCpu> StepCpu for Compared<C> {
    fn reset(&mut self, state: &vmlab_hv_lockstep::State, memory: &Memory) -> Result<(), CpuError> {
        self.csrs = state.csrs.keys().copied().collect();
        self.inner.reset(state, memory)
    }

    fn state(&mut self) -> Result<vmlab_hv_lockstep::State, CpuError> {
        let mut state = self.inner.state()?;
        state.csrs.retain(|csr, _| self.csrs.contains(csr));
        Ok(state)
    }

    fn memory(&self) -> &Memory {
        self.inner.memory()
    }

    fn step(&mut self) -> Result<Vec<MemoryWrite>, CpuError> {
        self.inner.step()
    }
}

/// What a stream ran: the instructions on its path, their forms, and the
/// instructions that round by the mode they rounded in: 0 to 4 for a mode
/// in the field, 8 to 12 for the dynamic mode and that value of `frm`.
#[derive(Clone, Debug, Default)]
pub struct Executed {
    pub steps: u64,
    pub forms: BTreeMap<String, u64>,
    pub modes: BTreeMap<u8, u64>,
}

/// Run `stream` on this core alone until its PC reaches the end of the
/// stream: the count of instructions on its path, by form. `Err` when the
/// core stops first, or when `cap` instructions do not reach the end.
pub fn executed(stream: &stream::Stream, cap: u64) -> Result<Executed, String> {
    let mut cpu = Rv64::new(stream.memory.clone());
    cpu.reset(&stream.initial, &stream.memory)
        .map_err(|e| e.0)?;
    let mut result = Executed::default();
    while cpu.cpu.state.pc != stream.end {
        if result.steps == cap {
            return Err(format!(
                "the stream does not reach its end in {cap} instructions"
            ));
        }
        let pc = cpu.cpu.state.pc;
        let memory = cpu.cpu.memory.inner();
        let low = memory.read(pc, 2).map_err(|e| e.0)?;
        let low = u16::from_le_bytes([low[0], low[1]]);
        let high = memory
            .read(pc + 2, 2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .unwrap_or(0);
        let insn = crate::decode::decode(low, high);
        *result.forms.entry(stream::form(&insn)).or_insert(0) += 1;
        if let Some(mode) = stream::rounding_mode(&insn, cpu.cpu.state.fcsr) {
            let dynamic = if insn.extra == 7 { 8 } else { 0 };
            *result.modes.entry(dynamic + mode).or_insert(0) += 1;
        }
        cpu.step().map_err(|e| e.0)?;
        result.steps += 1;
    }
    Ok(result)
}

/// Run `stream` on this core and on `oracle` in lockstep along its whole
/// path, and return what it ran.
pub fn lockstep_stream(
    oracle: &mut impl StepCpu,
    stream: &stream::Stream,
) -> Result<Executed, String> {
    let executed = executed(stream, 1 << 20)?;
    let mut core = Rv64::new(stream.memory.clone());
    vmlab_hv_lockstep::run(
        &mut core,
        oracle,
        &stream.initial,
        &stream.memory,
        executed.steps,
    )
    .map_err(|e| e.to_string())?;
    Ok(executed)
}
