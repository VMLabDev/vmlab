//! The second core behind the emulator backend (phase 3b, DESIGN.md E3e,
//! card C6): a riscv64 hart of `vmlab-hv-tcg-rv64` behind the same vCPU
//! loop as KVM and the aarch64 core.
//!
//! The hart runs on a [`GuestBus`], so a load or a store of a device
//! register is a bus access inside the instruction and no exit. A riscv64
//! hart has no call to the machine (E3m): SBI is OpenSBI's, in M-mode in
//! the guest, so the only exits are the halt of `wfi` and what stops the
//! core for good.
//!
//! The hart has the interrupt inputs of G4 as levels: the machine software
//! and timer lines, which the CLINT drives, and the machine and supervisor
//! external lines, which the PLIC drives ([`Rv64Vcpu::lines`]). Any thread
//! sets them. The core looks at them between two blocks, so an interrupt
//! waits for the end of the block that runs.
//!
//! The CLINT is the clock (G7a): `time` reads its `mtime`, and the vCPU
//! drives the CLINT's timer lines before and after each slice, and wakes
//! from `wfi` at the deadline of its hart's timer.

use std::sync::Arc;
use std::time::Duration;

use vmlab_hv_devices::IrqLine;
use vmlab_hv_devices::riscv::clint::{Clint, HartLines};
use vmlab_hv_tcg_rv64::csr::{INTERRUPTS, MEI, MSI, MTI, SEI, SSI};
use vmlab_hv_tcg_rv64::trap::Lines;
use vmlab_hv_tcg_rv64::{Cpu, Exit as CoreExit, State, Unknown};

use super::super::guest_bus::GuestBus;
use super::super::{Exit, Kick, VcpuBackend, VcpuState, Waker};
use crate::vm::ExitReason;

/// The most steps of one slice. An interrupt is taken inside the slice, at
/// the next block. The slice bounds how late a pause, a kick, and a timer
/// line of the CLINT that rises while the hart runs, are seen: 2^18 steps
/// are a few milliseconds of the interpreter.
const SLICE: u64 = 1 << 18;

/// The longest sleep of a halted hart whose timer has no deadline. A wake
/// ends the sleep at once, so this bounds only a wake that was lost.
const IDLE: Duration = Duration::from_millis(100);

/// The instructions between two JIT lines of a running hart (phase 3c
/// C1), as aarch64's `JIT_REPORT`.
const JIT_REPORT: u64 = 1_000_000_000;

/// Where the RAM of the riscv64 `virt` machine starts.
const RAM_BASE: u64 = 0x8000_0000;

/// One interrupt input of the hart: a bit of `mip` that any thread sets.
struct HartLine {
    lines: Arc<Lines>,
    mask: u64,
    waker: Arc<Waker>,
}

impl IrqLine for HartLine {
    fn set_level(&self, high: bool) {
        let was = self.lines.pending() & self.mask != 0;
        self.lines.set(self.mask, high);
        if high && !was {
            // A halted hart looks at its lines again.
            self.waker.notify();
        }
    }
}

/// The interrupt inputs of one hart, for the devices of the machine.
#[derive(Clone)]
pub struct Rv64Lines {
    /// The machine software interrupt (MSIP), from the CLINT.
    pub software: Arc<dyn IrqLine>,
    /// The machine timer interrupt (MTIP), from the CLINT.
    pub timer: Arc<dyn IrqLine>,
    /// The machine external interrupt (MEIP), from the PLIC.
    pub machine_external: Arc<dyn IrqLine>,
    /// The supervisor external interrupt (SEIP), from the PLIC.
    pub supervisor_external: Arc<dyn IrqLine>,
}

impl Rv64Lines {
    /// The two lines that the CLINT drives.
    pub fn clint(&self) -> HartLines {
        HartLines {
            software: self.software.clone(),
            timer: self.timer.clone(),
        }
    }
}

/// Whether a hart in `wfi` wakes with the lines `pending`: an enabled
/// interrupt is pending. The stored `mip` holds MSIP and MTIP as they were
/// at the start of the last step, so they are taken from the lines here,
/// as the next step of the core takes them.
fn wakes(state: &State, pending: u64) -> bool {
    let mip = (state.csr.mip & !(MSI | MTI)) | (pending & (MSI | MTI | MEI | SEI | SSI));
    mip & state.csr.mie & INTERRUPTS != 0
}

pub struct Rv64Vcpu {
    id: u8,
    cpu: Cpu<GuestBus>,
    waker: Arc<Waker>,
    lines: Rv64Lines,
    clint: Option<Arc<Clint>>,
    /// What the guest asked for and the hart does not have, as logged.
    logged: usize,
    /// The instruction count that the last pause logged.
    paused_at: u64,
    /// `VMLAB_HV_RV64_TRAPS`: step the hart one instruction at a time and
    /// log each trap it takes, for a comparison with QEMU's `-d int`.
    trace: bool,
    /// The windows of the boot lockstep that this hart still writes
    /// (`VMLAB_HV_RV64_WINDOWS`, DESIGN.md O3).
    windows: Option<super::super::windows::Windows>,
    /// The last PCs of a traced run, for the log of a page fault.
    recent: [u64; 48],
    recent_at: usize,
    /// The instruction count of the next JIT line.
    jit_report: u64,
}

impl Rv64Vcpu {
    /// The hart `id` in the state `state`, on `memory`. Its `mhartid` reads
    /// `id`.
    pub fn new(id: u8, memory: GuestBus, mut state: State) -> Self {
        state.csr.mhartid = u64::from(id);
        let waker = Arc::new(Waker::default());
        let mut cpu = Cpu::new(memory);
        cpu.state = state;
        // A block runs in the interpreter until its run `compile_at` (phase
        // 3c H6).
        cpu.set_compile_at(vmlab_hv_tcg_rv64::exec::vm_compile_at());
        let line = |mask| -> Arc<dyn IrqLine> {
            Arc::new(HartLine {
                lines: cpu.lines.clone(),
                mask,
                waker: waker.clone(),
            })
        };
        let lines = Rv64Lines {
            software: line(MSI),
            timer: line(MTI),
            machine_external: line(MEI),
            supervisor_external: line(SEI),
        };
        log::info!(
            "vcpu {id}: a riscv64 hart on {}",
            if cpu.jit() {
                format!(
                    "the JIT forms, a block compiled at its run {}",
                    cpu.compile_at()
                )
            } else {
                "the interpreter of the block form".to_string()
            }
        );
        Self {
            id,
            cpu,
            waker,
            lines,
            clint: None,
            logged: 0,
            paused_at: 0,
            trace: std::env::var_os("VMLAB_HV_RV64_TRAPS").is_some(),
            windows: super::super::windows::Windows::from_variable("VMLAB_HV_RV64_WINDOWS", id),
            recent: [0; 48],
            recent_at: 0,
            jit_report: JIT_REPORT,
        }
    }

    /// With the JIT on, every `JIT_REPORT` instructions: the JIT line of
    /// the hart (phase 3c C1), for the bench rows and the cards of 3c.
    fn log_jit(&mut self) {
        if self.cpu.executed < self.jit_report || !self.cpu.jit() {
            return;
        }
        self.jit_report = self.cpu.executed + JIT_REPORT;
        log::info!("vcpu {}: JIT: {}", self.id, self.cpu.jit_line(false));
    }

    /// The VM calls this after joining its vCPU workers: the JIT line of
    /// the whole run with the runs per block, and with `instructions` the
    /// instruction count of the boot that `bench/run.py` reads as
    /// `boot_mips`.
    pub(crate) fn report_end(&self, instructions: bool) {
        if instructions {
            eprintln!("boot instructions: {} {}", self.id, self.cpu.executed);
        }
        if self.cpu.executed > 0 {
            log::info!("vcpu {}: JIT: {}", self.id, self.cpu.jit_line(true));
        }
    }

    /// The interrupt inputs, for the CLINT and the PLIC of the machine.
    pub fn lines(&self) -> Rv64Lines {
        self.lines.clone()
    }

    /// Take `time` from the CLINT, and drive its timer lines from this
    /// vCPU. The first CLINT given stays.
    pub fn set_clint(&mut self, clint: Arc<Clint>) {
        let source = clint.clone();
        if self.cpu.lines.set_clock(move || source.mtime()) {
            self.clint = Some(clint);
        }
    }

    /// The core, for a harness that steps it and for the machine that
    /// resets it. The thread of the vCPU is parked.
    pub fn cpu(&mut self) -> &mut Cpu<GuestBus> {
        &mut self.cpu
    }

    /// The instructions that the hart has retired, counted also while the
    /// guest inhibits `minstret` (C10).
    pub fn instructions(&self) -> u64 {
        self.cpu.executed
    }

    /// One instruction of the hart, on the thread of the debug port while
    /// the machine stays paused (card C9). The CLINT drives the lines of
    /// the hart before and after it, as around a slice.
    pub fn debug_step(&mut self) -> Result<(), String> {
        self.tick();
        let trap = self.cpu.step();
        self.tick();
        self.log_unknown();
        match trap {
            None => Ok(()),
            Some(trap) => Err(format!(
                "vcpu {}: the hart stopped at the exception {trap:?} at {:#x}",
                self.id, self.cpu.state.pc
            )),
        }
    }

    /// The physical address of the virtual address `va` of a load in the
    /// mode that the hart runs in now, by the walk of its page tables.
    /// `None`: no valid mapping. PMP is not asked: the debug port reads
    /// RAM, not what the hart may.
    pub fn physical_address(&mut self, va: u64) -> Option<u64> {
        use vmlab_hv_tcg_rv64::mmu;
        let levels = mmu::levels(&self.cpu.state.csr, self.cpu.state.privilege);
        if levels == 0 {
            return Some(va);
        }
        let csrs = self.cpu.state.csr.clone();
        mmu::walk(
            &mut self.cpu.memory,
            &csrs,
            levels,
            va,
            vmlab_hv_tcg_rv64::pmp::Kind::Load,
        )
        .ok()
        .map(|walked| walked.page | (va & 0xfff))
    }

    /// `time` now, as the hart reads it.
    pub fn time(&self) -> u64 {
        self.cpu.lines.time()
    }

    fn tick(&self) {
        if let Some(clint) = &self.clint {
            clint.tick();
        }
    }

    /// How long until the timer line of this hart rises, when it can.
    fn timer_wait(&self) -> Option<Duration> {
        let clint = self.clint.as_ref()?;
        let deadline = clint.deadline(usize::from(self.id))?;
        Some(Duration::from_nanos(
            deadline.saturating_sub(clint.now_ns()),
        ))
    }

    fn wakes(&self) -> bool {
        wakes(&self.cpu.state, self.cpu.lines.pending())
    }

    /// Write what the guest asked for and this hart does not have to the
    /// log, each once (DESIGN.md G3e).
    fn log_unknown(&mut self) {
        if self.cpu.unknown.len() == self.logged {
            return;
        }
        self.logged = self.cpu.unknown.len();
        let unknown: Vec<String> = self.cpu.unknown.iter().map(Unknown::to_string).collect();
        log::warn!(
            "vcpu {}: the guest took the Illegal Instruction exception for: {}",
            self.id,
            unknown.join("; ")
        );
    }
}

impl Rv64Vcpu {
    /// Write the window of the lockstep that is due: the state of the hart
    /// as text and the RAM of the machine.
    fn write_window(&mut self) {
        let Some(windows) = &mut self.windows else {
            return;
        };
        let instructions = self.cpu.executed;
        if !windows.due(instructions) {
            return;
        }
        let number = windows.plan(instructions);
        let directory = windows.directory().to_path_buf();
        let start = vmlab_hv_tcg_rv64::oracle::window::Start {
            instructions,
            state: self.cpu.state.clone(),
        };
        let written = super::super::windows::write_ram(
            &self.cpu.memory,
            RAM_BASE,
            &directory.join(format!("window-{number}.ram")),
        )
        .and_then(|size| {
            // The text last: a window is whole when its text is there.
            std::fs::write(
                directory.join(format!("window-{number}.txt")),
                start.to_text(),
            )?;
            Ok(size)
        });
        match written {
            Ok(size) => log::info!(
                "vcpu {}: window {number} written after {instructions} instructions, at {:#x}, {} MiB of RAM",
                self.id,
                start.state.pc,
                size >> 20
            ),
            Err(error) => {
                log::error!(
                    "vcpu {}: window {number}: {error}: no more windows",
                    self.id
                );
                self.windows = None;
            }
        }
    }

    /// The page-table entries of `vaddr` under `satp`, for the log.
    fn walk(&mut self, vaddr: u64) -> String {
        use vmlab_hv_tcg::Memory;
        let satp = self.cpu.state.csr.satp;
        let levels = match satp >> 60 {
            8 => 3,
            9 => 4,
            _ => return format!("satp {satp:#x}"),
        };
        let mut table = satp & ((1 << 44) - 1);
        let mut out = format!("satp {satp:#x}");
        for level in (0..levels).rev() {
            let index = vaddr >> (12 + 9 * level) & 0x1ff;
            let address = (table << 12) + index * 8;
            let mut bytes = [0u8; 8];
            let _ = self.cpu.memory.read(address, &mut bytes);
            let entry = u64::from_le_bytes(bytes);
            out += &format!(" L{level}@{address:#x}={entry:#x}");
            if entry & 1 == 0 || entry & 0xe != 0 {
                break;
            }
            table = entry >> 10 & ((1 << 44) - 1);
        }
        out
    }

    /// One slice a step at a time, with a line in the log for each trap:
    /// the registers that a trap writes, when a step changed them.
    fn run_traced(&mut self, slice: u64) -> CoreExit {
        let traps = |state: &State| {
            let csr = &state.csr;
            (csr.mcause, csr.mepc, csr.scause, csr.sepc)
        };
        for _ in 0..slice {
            let before = traps(&self.cpu.state);
            let pc = self.cpu.state.pc;
            self.recent[self.recent_at % self.recent.len()] = pc;
            self.recent_at += 1;
            let instret = self.cpu.state.instret;
            if let Some(trap) = self.cpu.step() {
                return CoreExit::Trap(trap);
            }
            let after = traps(&self.cpu.state);
            if after != before {
                let csr = &self.cpu.state.csr;
                let (mode, cause, epc, tval) = if (after.0, after.1) != (before.0, before.1) {
                    ("m", csr.mcause, csr.mepc, csr.mtval)
                } else {
                    ("s", csr.scause, csr.sepc, csr.stval)
                };
                log::info!(
                    "vcpu {} trap {mode}: cause {cause:#x} epc {epc:#x} tval {tval:#x} from {pc:#x} to {:#x} at {instret}",
                    self.id,
                    self.cpu.state.pc,
                );
            }
            if after != before && matches!(self.cpu.state.csr.scause, 12 | 13 | 15) {
                let walk = self.walk(self.cpu.state.csr.stval);
                let n = self.recent.len();
                let recent: Vec<String> = (0..n)
                    .map(|i| format!("{:#x}", self.recent[(self.recent_at + i) % n]))
                    .collect();
                log::info!(
                    "vcpu {} page fault walk: {walk}; the last PCs: {}",
                    self.id,
                    recent.join(" ")
                );
            }
            if self.cpu.waiting {
                return CoreExit::Wait;
            }
        }
        CoreExit::Budget
    }
}

impl VcpuBackend for Rv64Vcpu {
    fn run(&mut self, running: bool) -> Exit {
        // No exit of this backend leaves an access open.
        if !running {
            return Exit::Again;
        }
        self.waker.clear();
        self.tick();
        // A slice ends at the next window of the lockstep.
        let slice = self
            .windows
            .as_ref()
            .and_then(|windows| windows.left(self.cpu.executed))
            .map_or(SLICE, |left| left.clamp(1, SLICE));
        let exit = if self.trace {
            self.run_traced(slice)
        } else {
            self.cpu.run(slice)
        };
        self.log_jit();
        self.write_window();
        self.tick();
        self.log_unknown();
        match exit {
            CoreExit::Budget => Exit::Again,
            CoreExit::Wait => Exit::Halt,
            // `trap_exits` is off on a machine: the core takes every trap.
            CoreExit::Trap(trap) => Exit::Fail(ExitReason::Error(format!(
                "vcpu {}: the hart stopped at the exception {:?} at {:#x}",
                self.id, trap, self.cpu.state.pc
            ))),
        }
    }

    /// Say what the hart ran up to the pause, once for each pause after
    /// instructions ran.
    fn parking(&mut self) {
        let instructions = self.instructions();
        if instructions == self.paused_at {
            return;
        }
        self.paused_at = instructions;
        let jit = self.cpu.jit_counts();
        log::info!(
            "vcpu {}: paused after {} instructions, {} translated blocks, {} compiled, {} runs of compiled code, {} replay checks; pc {:#x} in {:?}{}, mstatus {:#x}, ra {:#x}",
            self.id,
            instructions,
            self.cpu.translations,
            jit.compiled,
            jit.runs,
            jit.checked,
            self.cpu.state.pc,
            self.cpu.state.privilege,
            if self.cpu.waiting { " (wfi)" } else { "" },
            self.cpu.state.mstatus,
            self.cpu.state.x[1]
        );
    }

    /// `wfi`: sleep until an enabled interrupt is pending, the timer of the
    /// hart rises, or a kick. The lines are levels, so a wake that comes
    /// first is seen.
    fn wait(&mut self) {
        loop {
            self.tick();
            if self.wakes() || self.waker.kicked() {
                return;
            }
            let timeout = self.timer_wait().unwrap_or(IDLE).min(IDLE);
            let waker = &self.waker;
            let state = &self.cpu.state;
            let lines = &self.cpu.lines;
            waker.wait(timeout, || waker.kicked() || wakes(state, lines.pending()));
        }
    }

    fn kick(&self) -> Kick {
        Kick::Wake(self.waker.clone())
    }

    fn state(&mut self) -> Result<VcpuState, String> {
        Ok(VcpuState::Riscv64(Box::new(self.cpu.state.clone())))
    }

    fn set_state(&mut self, state: &VcpuState) -> Result<(), String> {
        let VcpuState::Riscv64(state) = state else {
            return Err("an emulated riscv64 vCPU takes the state of a riscv64 hart".into());
        };
        // A restore and a write of the debug port: the translations and
        // the TLBs are built again from the new state.
        self.cpu.state = (**state).clone();
        self.cpu.state.csr.mhartid = u64::from(self.id);
        self.cpu.waiting = false;
        self.cpu.reservation = None;
        self.cpu.flush();
        Ok(())
    }
}
