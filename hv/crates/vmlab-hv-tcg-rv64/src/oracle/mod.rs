//! The tools of the instruction lockstep against the Sail model (DESIGN.md
//! O1): this core behind the `StepCpu` seam of `vmlab-hv-lockstep`, the
//! stream generator, and the committed regression corpus that the merge bar
//! replays without the oracle library.
//!
//! Sources read: none. This file holds no instruction semantics.

pub mod corpus;
pub mod differential;
pub mod stream;
pub mod window;

use crate::exec::Cpu;
use crate::state::{FCSR, FFLAGS, FRM, MCYCLE, MINSTRET, MSTATUS, Privilege, State};
pub mod privileged;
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
    /// The CLINT and the interrupt generator of the model's platform.
    pub platform: Platform,
}

impl OracleMemory {
    pub fn new(mut memory: Memory) -> Self {
        memory.take_writes();
        Self {
            memory,
            identity: vmlab_hv_tcg::next_identity(),
            generation: 0,
            pages: BTreeMap::new(),
            platform: Platform::default(),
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
        if Platform::device(address) {
            let value = self
                .platform
                .read(address, bytes.len())
                .ok_or(vmlab_hv_tcg::Error::Memory(address))?;
            bytes.copy_from_slice(&value.to_le_bytes()[..bytes.len()]);
            return Ok(());
        }
        bytes.copy_from_slice(
            self.memory
                .read(address, bytes.len())
                .map_err(|_| vmlab_hv_tcg::Error::Memory(address))?,
        );
        Ok(())
    }

    fn write(&mut self, address: u64, bytes: &[u8]) -> vmlab_hv_tcg::Result<()> {
        if Platform::device(address) {
            let mut value = [0u8; 8];
            value[..bytes.len().min(8)].copy_from_slice(&bytes[..bytes.len().min(8)]);
            return if self
                .platform
                .write(address, u64::from_le_bytes(value), bytes.len())
            {
                Ok(())
            } else {
                Err(vmlab_hv_tcg::Error::Memory(address))
            };
        }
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
        // The I/O region of the model reserves nothing and runs no AMO.
        if Platform::device(address) {
            return Err(vmlab_hv_tcg::Error::Memory(address));
        }
        self.read(address, bytes)?;
        Ok(self.generation)
    }

    fn store_conditional(
        &mut self,
        address: u64,
        bytes: &[u8],
        generation: u64,
    ) -> vmlab_hv_tcg::Result<bool> {
        if Platform::device(address) {
            return Err(vmlab_hv_tcg::Error::Memory(address));
        }
        if generation != self.generation {
            return Ok(false);
        }
        self.write(address, bytes)?;
        Ok(true)
    }

    fn transaction_lock(&self) -> Option<std::sync::Arc<parking_lot::ReentrantMutex<()>>> {
        None
    }

    fn ram_bounds(&self, address: u64) -> Option<(u64, u64)> {
        let last = self.memory.base + self.memory.bytes().len() as u64 - 1;
        (self.memory.base..=last)
            .contains(&address)
            .then_some((self.memory.base, last))
    }

    fn compare_and_store(
        &mut self,
        address: u64,
        expected: &[u8],
        new: &[u8],
    ) -> vmlab_hv_tcg::Result<bool> {
        if Platform::device(address) {
            return Err(vmlab_hv_tcg::Error::Memory(address));
        }
        let mut now = [0u8; 16];
        let now = &mut now[..expected.len()];
        self.read(address, now)?;
        if now != expected {
            return Ok(false);
        }
        self.write(address, new)?;
        Ok(true)
    }
}

/// The devices of the Sail model that a privileged stream reaches, as this
/// side keeps them: the CLINT (`msip`, `mtimecmp`, `mtime`) and the simple
/// interrupt generator of `rv64-3b.json` (the model's `sig_store`), whose
/// levels become the lines of the core. `mtime` moves once per step, after
/// it, as the model's `tick_clock` does, and `mtimecmp` starts at zero as
/// the model's does, so MTIP is high until a stream moves it.
#[derive(Clone, Debug, Default)]
pub struct Platform {
    pub msip: bool,
    pub mtimecmp: u64,
    pub mtime: u64,
    /// MEIP, SEIP, MSIP and SSIP of the interrupt generator, as `mip` bits.
    pub sig: u64,
}

/// The CLINT of the model's platform.
pub const CLINT: u64 = 0x200_0000;
pub const CLINT_SIZE: u64 = 0xc000;
pub const MTIMECMP: u64 = CLINT + 0x4000;
pub const MTIME: u64 = CLINT + 0xbff8;
/// The simple interrupt generator of the model's platform.
pub const SIG: u64 = 0xc00_0000;

impl Platform {
    /// The lines that the devices drive now.
    pub fn lines(&self) -> u64 {
        use crate::csr::{MSI, MTI};
        let mut lines = self.sig;
        if self.msip {
            lines |= MSI;
        }
        if self.mtimecmp <= self.mtime {
            lines |= MTI;
        }
        lines
    }

    fn device(address: u64) -> bool {
        (CLINT..CLINT + CLINT_SIZE).contains(&address) || (SIG..SIG + 12).contains(&address)
    }

    fn read(&self, address: u64, len: usize) -> Option<u64> {
        let fit = |value: u64, low: u64| -> Option<u64> {
            match (len, address - low) {
                (8, 0) => Some(value),
                (4, 0) => Some(value & 0xffff_ffff),
                (4, 4) => Some(value >> 32),
                _ => None,
            }
        };
        match address {
            CLINT if len == 4 || len == 8 => Some(u64::from(self.msip)),
            a if (MTIMECMP..MTIMECMP + 8).contains(&a) => fit(self.mtimecmp, MTIMECMP),
            a if (MTIME..MTIME + 8).contains(&a) => fit(self.mtime, MTIME),
            SIG if len == 4 => Some(0x0001_0001),
            a if a == SIG + 4 && len == 4 => Some(0),
            _ => None,
        }
    }

    fn write(&mut self, address: u64, value: u64, len: usize) -> bool {
        use crate::csr::{MEI, MSI, SEI, SSI};
        let set = |old: u64, low: u64| -> Option<u64> {
            match (len, address - low) {
                (8, 0) => Some(value),
                (4, 0) => Some((old & !0xffff_ffff) | (value & 0xffff_ffff)),
                (4, 4) => Some((old & 0xffff_ffff) | value << 32),
                _ => None,
            }
        };
        match address {
            CLINT if len == 4 || len == 8 => {
                self.msip = value & 1 == 1;
                true
            }
            a if (MTIMECMP..MTIMECMP + 8).contains(&a) && (len == 8 || a % 8 == 0) => {
                // The model's `clint_store` takes `mtimecmp` whole or by its
                // low word, and the high word at `MTIMECMP + 4`.
                match set(self.mtimecmp, MTIMECMP) {
                    Some(new) => {
                        self.mtimecmp = new;
                        true
                    }
                    None => false,
                }
            }
            a if a == MTIMECMP + 4 && len == 4 => {
                self.mtimecmp = (self.mtimecmp & 0xffff_ffff) | value << 32;
                true
            }
            a if (MTIME..MTIME + 8).contains(&a) => match set(self.mtime, MTIME) {
                Some(new) => {
                    self.mtime = new;
                    true
                }
                None => false,
            },
            SIG if len == 4 => true,
            a if a == SIG + 4 && len == 4 => {
                let mask = value & 0x7fff_ffff;
                if mask & !(MEI | SEI | MSI | SSI) != 0 {
                    return false;
                }
                if value >> 31 & 1 == 1 {
                    self.sig |= mask;
                } else {
                    self.sig &= !mask;
                }
                true
            }
            _ => false,
        }
    }
}

/// This core behind the `StepCpu` seam: the left side of a lockstep. Its
/// state holds the CSRs that the state of its last reset names.
pub struct Rv64 {
    cpu: Cpu<OracleMemory>,
    csrs: Vec<u16>,
    /// The JIT forms of the core are on (G8, O2): its default unless
    /// `VMLAB_HV_JIT` turns them off.
    jit: bool,
}

impl Rv64 {
    pub fn new(memory: Memory) -> Self {
        let cpu = Cpu::new(OracleMemory::new(memory));
        let jit = cpu.jit();
        Self {
            cpu,
            csrs: COMPARED_CSRS.to_vec(),
            jit,
        }
    }

    /// The same core with the JIT forms on or off, for every reset after.
    pub fn with_jit(mut self, on: bool) -> Self {
        self.jit = on;
        self.cpu.set_jit(on);
        self
    }

    pub fn cpu(&self) -> &Cpu<OracleMemory> {
        &self.cpu
    }

    /// Give the lines and the clock of the platform to the core.
    fn drive(&mut self) {
        let platform = &self.cpu.memory.platform;
        let lines = platform.lines();
        let time = platform.mtime;
        let pins = &self.cpu.lines;
        pins.set(u64::MAX, false);
        pins.set(lines, true);
        pins.set_time(time);
    }
}

/// The CSRs that a lockstep of the privileged group (card C4) compares:
/// every machine and supervisor CSR that the adapter of the Sail C model
/// reads and writes, and the FP ones. The read-only identity CSRs and the
/// counters are covered by the probes of `tests/csrs.rs`.
pub const PRIVILEGED_CSRS: &[u16] = &[
    0x001, 0x002, 0x003, 0x100, 0x104, 0x105, 0x106, 0x10a, 0x140, 0x141, 0x142, 0x143, 0x144,
    0x180, 0x300, 0x301, 0x302, 0x303, 0x304, 0x305, 0x306, 0x30a, 0x320, 0x323, 0x340, 0x341,
    0x342, 0x343, 0x344, 0x3a0, 0x3a2, 0x3b0, 0x3b1, 0x3b2, 0x3b3, 0x3b4, 0x3b5, 0x3b6, 0x3b7,
    0x3b8, 0x3b9, 0x3ba, 0x3bb, 0x3bc, 0x3bd, 0x3be, 0x3bf, 0xb00, 0xb02, 0xb03,
];

/// The lockstep state of a core state, with every CSR of
/// `PRIVILEGED_CSRS` as the model's `read_CSR` gives it.
pub fn to_lockstep(state: &State) -> vmlab_hv_lockstep::State {
    vmlab_hv_lockstep::State {
        gpr: state.x,
        fpr: state.f,
        pc: state.pc,
        privilege: state.privilege as u8,
        virtualized: false,
        csrs: PRIVILEGED_CSRS
            .iter()
            .map(|&csr| (csr, crate::csr::read(state, csr, 0)))
            .collect(),
    }
}

/// The core state that the lockstep state `state` names. Its CSRs are
/// written as the adapter of the model writes them, through `write_CSR`
/// in the order of their numbers, so the WARL rules apply to both sides
/// alike; a CSR that `state` does not name keeps its reset value.
fn from_lockstep(state: &vmlab_hv_lockstep::State) -> Result<State, CpuError> {
    let mut core = State {
        x: state.gpr,
        pc: state.pc,
        privilege: match state.privilege {
            0 => Privilege::User,
            1 => Privilege::Supervisor,
            3 => Privilege::Machine,
            other => return Err(CpuError(format!("no privilege {other}"))),
        },
        f: state.fpr,
        ..State::default()
    };
    for (&csr, &value) in &state.csrs {
        if crate::csr::lookup(csr).is_none() || csr >> 10 == 3 {
            return Err(CpuError(format!("the core does not write CSR {csr:#x}")));
        }
        crate::csr::write(&mut core, csr, value);
    }
    Ok(core)
}

/// `state` with each CSR as it reads after the writes of a reset: the
/// initial state of a run must name the values that both sides then show
/// (`sstatus` and `misa` read what the writes of the others leave).
pub fn legalized(state: &vmlab_hv_lockstep::State) -> vmlab_hv_lockstep::State {
    let core = from_lockstep(state).expect("a state of this core");
    let mut legal = to_lockstep(&core);
    legal.csrs.retain(|csr, _| state.csrs.contains_key(csr));
    legal.privilege = state.privilege;
    legal
}

impl StepCpu for Rv64 {
    fn reset(&mut self, state: &vmlab_hv_lockstep::State, memory: &Memory) -> Result<(), CpuError> {
        if state.virtualized {
            return Err(CpuError("the core has no H".into()));
        }
        self.cpu = Cpu::new(OracleMemory::new(memory.clone()));
        self.cpu.set_jit(self.jit);
        self.cpu.state = from_lockstep(state)?;
        self.csrs = state.csrs.keys().copied().collect();
        self.drive();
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
        self.drive();
        if let Some(trap) = self.cpu.step() {
            return Err(CpuError(format!(
                "the core stops at {:#x}: {trap:?}",
                self.cpu.state.pc
            )));
        }
        let platform = &mut self.cpu.memory.platform;
        platform.mtime = platform.mtime.wrapping_add(1);
        self.drive();
        Ok(self.cpu.memory.memory.take_writes())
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
    while cpu.cpu.state.pc != stream.end || cpu.cpu.waiting {
        if result.steps == cap {
            return Err(format!(
                "the stream does not reach its end in {cap} instructions\n  {}",
                context(stream, cap)
            ));
        }
        // The rounding mode of an FP instruction, read before it runs, from
        // the image where the PC is in it (the FP streams run untranslated).
        let pc = cpu.cpu.state.pc;
        let memory = cpu.cpu.memory.inner();
        if let Ok(low) = memory.read(pc, 2) {
            let low = u16::from_le_bytes([low[0], low[1]]);
            let high = memory
                .read(pc + 2, 2)
                .map(|b| u16::from_le_bytes([b[0], b[1]]))
                .unwrap_or(0);
            let insn = crate::decode::decode(low, high);
            if let Some(mode) = stream::rounding_mode(&insn, cpu.cpu.state.fcsr) {
                let dynamic = if insn.extra == 7 { 8 } else { 0 };
                *result.modes.entry(dynamic + mode).or_insert(0) += 1;
            }
        }
        cpu.step().map_err(|e| e.0)?;
        result.steps += 1;
        // The form of the instruction that the step ran or trapped on; a
        // step that took an interrupt, waited or failed its fetch has none.
        let form = match cpu.cpu.fetched {
            Some(raw) => stream::form(&crate::decode::decode(raw as u16, (raw >> 16) as u16)),
            None if cpu.cpu.waiting => "<wait>".to_string(),
            None => "<trap>".to_string(),
        };
        *result.forms.entry(form).or_insert(0) += 1;
    }
    Ok(result)
}

/// The state of this core after `steps` steps of `stream`, in words: for
/// the report of a divergence.
pub fn context(stream: &stream::Stream, steps: u64) -> String {
    let mut cpu = Rv64::new(stream.memory.clone());
    if let Err(error) = cpu.reset(&stream.initial, &stream.memory) {
        return error.0;
    }
    for _ in 0..steps {
        if cpu.step().is_err() {
            break;
        }
    }
    let s = cpu.cpu.state.clone();
    let levels = crate::mmu::levels(&s.csr, s.privilege);
    let walk = if levels > 0 {
        format!(
            "{:x?}",
            crate::mmu::walk(
                &mut cpu.cpu.memory,
                &s.csr,
                levels,
                s.pc,
                crate::pmp::Kind::Fetch
            )
        )
    } else {
        "bare".to_string()
    };
    let tlb = cpu.cpu.mmu.translate(
        &mut cpu.cpu.memory,
        &s,
        s.pc,
        4,
        crate::pmp::Kind::Fetch,
        s.privilege,
    );
    let platform = cpu.cpu.memory.platform.clone();
    let code: Vec<u8> = (0..16)
        .map(|i| {
            let mut b = [0u8];
            let _ = vmlab_hv_tcg::Memory::read(&mut cpu.cpu.memory, s.pc.wrapping_add(i), &mut b);
            b[0]
        })
        .collect();
    format!(
        "core after {steps} steps: waiting {}, platform {platform:x?}, code at the PC {code:02x?}, walk of the PC {walk}, TLB {tlb:x?}; pc={:#x} privilege={:?} mstatus={:#x} satp={:#x} medeleg={:#x} mideleg={:#x} mie={:#x} mip={:#x} lines={:#x} pmpcfg={:x?} pmpaddr={:x?} x={:x?}",
        cpu.cpu.waiting,
        s.pc,
        s.privilege,
        s.mstatus,
        s.csr.satp,
        s.csr.medeleg,
        s.csr.mideleg,
        s.csr.mie,
        s.csr.mip,
        cpu.cpu.lines.pending(),
        s.csr.pmpcfg,
        s.csr.pmpaddr,
        s.x
    )
}

/// Run `stream` on this core and on `oracle` in lockstep along its whole
/// path, and return what it ran.
pub fn lockstep_stream(
    oracle: &mut impl StepCpu,
    stream: &stream::Stream,
) -> Result<Executed, String> {
    let jit = Rv64::new(stream.memory.clone()).jit;
    lockstep_stream_with(oracle, stream, jit)
}

/// `lockstep_stream` with the JIT forms of this core on or off (O2).
pub fn lockstep_stream_with(
    oracle: &mut impl StepCpu,
    stream: &stream::Stream,
    jit: bool,
) -> Result<Executed, String> {
    let executed = executed(stream, 1 << 20)?;
    let mut core = Rv64::new(stream.memory.clone()).with_jit(jit);
    vmlab_hv_lockstep::run(
        &mut core,
        oracle,
        &stream.initial,
        &stream.memory,
        executed.steps,
    )
    .map_err(|e| {
        let step = match &e {
            vmlab_hv_lockstep::RunError::Divergence(d) => d.step.saturating_sub(1),
            vmlab_hv_lockstep::RunError::Cpu { step, .. } => step.saturating_sub(1),
        };
        format!("{e}\n  {}", context(stream, step))
    })?;
    Ok(executed)
}
