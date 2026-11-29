//! The cores of the Apple M1 machine as card Z2 builds them (phase asahi
//! E2, H5, A2a): the CPU of the bring-up at EL1, `vmlab-v8.0` with the part
//! number of an M1 core in `MIDR_EL1`, the affinity of an M1 core in
//! `MPIDR_EL1`, the Apple registers that m1n1 and Linux touch as stored
//! rows (M2), the fast IPI, and the FIQ line of each core with its sources.
//! The CPU model `apple-m1` with its 364 rows and two core types is card
//! Z3.
//!
//! Sources: W1, the Asahi pages "System Registers" (the fast IPI
//! registers, their fields and the four kinds of a request; `SIQ_CFG`;
//! `CYC_OVRD`) and "Apple Interrupt Controller (AIC)" (the timers bypass
//! the AIC and are wired to FIQ); W2, m1n1 v1.9.9 (`src/cpu_regs.h` for the
//! encodings of the registers that it uses outside its hypervisor,
//! `src/chickens.c`, `src/smp.c` for how it sends a fast IPI, `src/midr.h`
//! for the part numbers); W4, Linux's `irq-apple-aic.c` (the FIQ sources it
//! checks, the fast IPI it sends and clears, `PMCR0` and the uncore PMU
//! control it writes at init) and the `cpu@` nodes of `t8103.dtsi` for the
//! affinities. Read for facts, nothing copied.
//!
//! - **The identity.** CPUs 0 to 3 are the Icestorm cores of the E cluster
//!   (part 0x22, affinity `0x0` to `0x3`), CPUs 4 to 7 the Firestorm cores
//!   of the P cluster (part 0x23, affinity `0x10100` to `0x10103`). The
//!   variant and revision of `MIDR_EL1` are vmlab-hv's own (1 and 1, V3
//!   source 4): no open text that this card read gives them, and m1n1 and
//!   Linux branch on the part only.
//! - **The stored rows.** Each register of [`STORED`] reads what was last
//!   written to it, from 0 at the start of the core, at EL1. At EL0 it is
//!   undefined. An encoding outside the table is undefined, as before, and
//!   the CPU's log names it (R1).
//! - **The fast IPI (A2a).** A write of `IPI_RR_LOCAL_EL1` names a core of
//!   the writer's cluster in bits 7:0; `IPI_RR_GLOBAL_EL1` names a cluster
//!   in bits 23:16 too. Bits 29:28 are the kind: 0 (now) and 3 (no wake)
//!   set the target's pending bit at once, 2 (deferred) sets it after the
//!   count of 24 MHz ticks in `IPI_CR_EL1`, 1 (retract) cancels a deferred
//!   request that has not arrived. The pending bit is bit 0 of
//!   `IPI_SR_EL1`, which a write of 1 clears. "No wake" wakes a core in
//!   `WFI` here, as any FIQ does (mark D). A deferred request arrives at
//!   the machine's next poll after its count, within a millisecond.
//! - **The FIQ line (H5).** High while one of its sources is: the physical
//!   and the virtual timer of the core (their outputs, which the core
//!   masks with `IMASK`), and the fast IPI pending bit. The PMU interrupt
//!   is no source before card Z6. `VM_TMR_FIQ_ENA_EL2` and the timers of
//!   EL2 are the entry at EL2 (card Z5).

use std::sync::Arc;

use parking_lot::Mutex;
use vmlab_hv_devices::IrqLine;
use vmlab_hv_tcg_aarch64::State;
use vmlab_hv_tcg_aarch64::sysreg::{self, encoding};

/// The most cores: the two clusters of four.
pub const MAX_CPUS: usize = 8;
pub const CORES_PER_CLUSTER: usize = 4;

/// Apple's implementer code, and the parts of the T8103's cores.
const IMPLEMENTER: u64 = 0x61;
pub const PART_ICESTORM: u64 = 0x22;
pub const PART_FIRESTORM: u64 = 0x23;

/// The cluster of CPU `id`: 0 for the E cluster, 1 for the P cluster.
pub fn cluster(id: usize) -> usize {
    id / CORES_PER_CLUSTER
}

/// The core of CPU `id` in its cluster.
pub fn core(id: usize) -> usize {
    id % CORES_PER_CLUSTER
}

/// The affinity of CPU `id` in `MPIDR_EL1`, and the `reg` of its node in
/// the Linux tree: Aff0 the core; Aff1 the cluster and Aff2 1 on the P
/// cluster.
pub fn affinity(id: usize) -> u64 {
    match cluster(id) {
        0 => core(id) as u64,
        _ => 0x1_0100 | core(id) as u64,
    }
}

/// `MIDR_EL1` of CPU `id`.
pub fn midr(id: usize) -> u64 {
    let part = if cluster(id) == 0 {
        PART_ICESTORM
    } else {
        PART_FIRESTORM
    };
    IMPLEMENTER << 24 | 1 << 20 | 0xf << 16 | part << 4 | 1
}

/// The `reg` of CPU `id` in the ADT, as m1n1 reads it: the core in bits
/// 7:0, the cluster in bits 10:8, the die (0) in bits 14:11.
pub fn adt_reg(id: usize) -> u32 {
    (cluster(id) << 8 | core(id)) as u32
}

/// Give the state of CPU `id` the identity of its M1 core.
pub fn identify(state: &mut State, id: usize) {
    use vmlab_hv_tcg_aarch64::sysreg::reg;
    let mpidr = &mut state.system.regs[reg::MPIDR_EL1];
    *mpidr = (*mpidr & !0xff_ffff) | affinity(id);
    state.system.regs[sysreg::index("MIDR_EL1")] = midr(id);
}

const fn row(op1: u16, crn: u16, crm: u16, op2: u16) -> u16 {
    encoding(3, op1, crn, crm, op2)
}

pub const IPI_RR_LOCAL: u16 = row(5, 15, 0, 0);
pub const IPI_RR_GLOBAL: u16 = row(5, 15, 0, 1);
pub const IPI_SR: u16 = row(5, 15, 1, 1);
pub const IPI_CR: u16 = row(5, 15, 3, 1);

/// The Apple registers that are stored rows in card Z2 (M2): those that
/// m1n1 v1.9.9 uses outside its hypervisor, including its per-core setup
/// of both M1 cores, and those that Linux's AIC and PMU drivers use, by
/// the names of m1n1. The four fast IPI registers have behaviour and are
/// not here.
pub const STORED: &[(&str, u16)] = &[
    ("HID0", row(0, 15, 0, 0)),
    ("EHID0", row(0, 15, 0, 1)),
    ("HID26", row(0, 15, 0, 3)),
    ("HID27", row(0, 15, 0, 4)),
    ("HID1", row(0, 15, 1, 0)),
    ("EHID20", row(0, 15, 1, 2)),
    ("HID21", row(0, 15, 1, 3)),
    ("HID3", row(0, 15, 3, 0)),
    ("EHID3", row(0, 15, 3, 1)),
    ("HID4", row(0, 15, 4, 0)),
    ("EHID4", row(0, 15, 4, 1)),
    ("HID5", row(0, 15, 5, 0)),
    ("HID6", row(0, 15, 6, 0)),
    ("HID7", row(0, 15, 7, 0)),
    ("EHID7", row(0, 15, 7, 1)),
    ("HID8", row(0, 15, 8, 0)),
    ("HID9", row(0, 15, 9, 0)),
    ("EHID9", row(0, 15, 9, 1)),
    ("EHID10", row(0, 15, 10, 1)),
    ("HID11", row(0, 15, 11, 0)),
    ("EHID11", row(0, 15, 11, 1)),
    ("HID18", row(0, 15, 11, 2)),
    ("EHID18", row(0, 15, 11, 3)),
    ("HID12", row(0, 15, 12, 0)),
    ("HID11_LEGACY", row(0, 15, 13, 0)),
    ("HID13", row(0, 15, 14, 0)),
    ("HID14", row(0, 15, 15, 0)),
    ("HID16", row(0, 15, 15, 2)),
    ("CTRR_C_LWR_EL1", row(0, 11, 0, 0)),
    ("CTRR_C_UPR_EL1", row(0, 11, 0, 1)),
    ("PMCR0", row(1, 15, 0, 0)),
    ("PMCR1", row(1, 15, 1, 0)),
    ("AGTCNTRDIR_EL1", row(1, 15, 1, 5)),
    ("PMESR0", row(1, 15, 5, 0)),
    ("PMESR1", row(1, 15, 6, 0)),
    ("PMSR", row(1, 15, 13, 0)),
    ("PMC0", row(2, 15, 0, 0)),
    ("PMC1", row(2, 15, 1, 0)),
    ("PMC2", row(2, 15, 2, 0)),
    ("PMC3", row(2, 15, 3, 0)),
    ("PMC4", row(2, 15, 4, 0)),
    ("PMC5", row(2, 15, 5, 0)),
    ("PMC6", row(2, 15, 6, 0)),
    ("PMC7", row(2, 15, 7, 0)),
    ("PMC8", row(2, 15, 9, 0)),
    ("PMC9", row(2, 15, 10, 0)),
    ("LSU_ERR_STS", row(3, 15, 0, 0)),
    ("LSU_ERR_CTL", row(3, 15, 1, 0)),
    ("E_LSU_ERR_STS", row(3, 15, 2, 0)),
    ("L2C_ERR_STS", row(3, 15, 8, 0)),
    ("L2C_ERR_ADR", row(3, 15, 9, 0)),
    ("L2C_ERR_INF", row(3, 15, 10, 0)),
    ("FED_ERR_STS", row(4, 15, 0, 0)),
    ("E_FED_ERR_STS", row(4, 15, 0, 2)),
    ("AMX_CTL_EL1", row(4, 15, 1, 4)),
    ("AMX_CTX_EL1", row(4, 15, 5, 0)),
    ("SIQ_CFG_EL1", row(4, 15, 10, 4)),
    ("AGTCNTRDIR_EL12", row(4, 15, 14, 6)),
    ("VM_TMR_FIQ_ENA_EL2", row(5, 15, 1, 3)),
    ("ACC_CFG", row(5, 15, 4, 0)),
    ("CYC_OVRD", row(5, 15, 5, 0)),
    ("ACC_OVRD", row(5, 15, 6, 0)),
    ("MMU_ERR_STS", row(6, 15, 0, 0)),
    ("SPRR_CONFIG_EL1", row(6, 15, 1, 0)),
    ("GXF_CONFIG_EL1", row(6, 15, 1, 2)),
    ("SPRR_PERM_EL0", row(6, 15, 1, 5)),
    ("SPRR_PERM_EL1", row(6, 15, 1, 6)),
    ("E_MMU_ERR_STS", row(6, 15, 2, 0)),
    ("GXF_STATUS_EL1", row(6, 15, 8, 0)),
    ("GXF_ENTER_EL1", row(6, 15, 8, 1)),
    ("GXF_ABORT_EL1", row(6, 15, 8, 2)),
    ("VBAR_GL12", row(6, 15, 9, 2)),
    ("SP_GL12", row(6, 15, 10, 0)),
    ("VBAR_GL1", row(6, 15, 10, 2)),
    ("SPSR_GL1", row(6, 15, 10, 3)),
    ("ASPSR_GL1", row(6, 15, 10, 4)),
    ("ESR_GL1", row(6, 15, 10, 5)),
    ("ELR_GL1", row(6, 15, 10, 6)),
    ("FAR_GL1", row(6, 15, 10, 7)),
    ("GXF_ENTER_EL12", row(6, 15, 15, 2)),
    ("GXF_ABORT_EL12", row(6, 15, 15, 3)),
    ("UPMCR0", row(7, 15, 0, 4)),
    ("UPMSR", row(7, 15, 6, 4)),
];

/// The FIQ sources of a core.
pub const FIQ_TIMER_PHYSICAL: u32 = 1 << 0;
pub const FIQ_TIMER_VIRTUAL: u32 = 1 << 1;
pub const FIQ_FAST_IPI: u32 = 1 << 2;

/// The FIQ line of one core and the levels of its sources.
pub struct CoreFiq {
    sources: Mutex<u32>,
    line: Arc<dyn IrqLine>,
}

impl CoreFiq {
    pub fn new(line: Arc<dyn IrqLine>) -> Self {
        line.set_level(false);
        Self {
            sources: Mutex::new(0),
            line,
        }
    }

    /// Set the level of `source`, and the line to whether any is high.
    pub fn set(&self, source: u32, high: bool) {
        let mut sources = self.sources.lock();
        let before = *sources != 0;
        if high {
            *sources |= source;
        } else {
            *sources &= !source;
        }
        let after = *sources != 0;
        if before != after {
            self.line.set_level(after);
        }
    }

    pub fn sources(&self) -> u32 {
        *self.sources.lock()
    }
}

/// One FIQ source of a core as an interrupt line: a timer output.
pub struct FiqSource {
    pub fiq: Arc<CoreFiq>,
    pub source: u32,
}

impl IrqLine for FiqSource {
    fn set_level(&self, high: bool) {
        self.fiq.set(self.source, high);
    }
}

/// The kinds of a fast IPI request (bits 29:28).
const KIND_RETRACT: u64 = 1;
const KIND_DEFERRED: u64 = 2;

/// The cores of the machine: their FIQ lines, the fast IPI and the stored
/// rows. Shared by the register hooks of every vCPU and the machine.
pub struct Cores {
    fiq: Vec<Arc<CoreFiq>>,
    /// The stored rows of each core, in the order of [`STORED`].
    stored: Vec<Mutex<Vec<u64>>>,
    /// `IPI_CR_EL1`, one register for the machine (W1: "global").
    ipi_cr: Mutex<u64>,
    /// The deferred request that waits for each core: the count of the
    /// machine's counter at which it arrives.
    deferred: Mutex<Vec<Option<u64>>>,
    /// The machine's 24 MHz counter now.
    counter: Arc<dyn Fn() -> u64 + Send + Sync>,
}

impl Cores {
    pub fn new(fiq: Vec<Arc<CoreFiq>>, counter: Arc<dyn Fn() -> u64 + Send + Sync>) -> Self {
        let cpus = fiq.len();
        assert!((1..=MAX_CPUS).contains(&cpus));
        Self {
            fiq,
            stored: (0..cpus)
                .map(|_| Mutex::new(vec![0; STORED.len()]))
                .collect(),
            ipi_cr: Mutex::new(0),
            deferred: Mutex::new(vec![None; cpus]),
            counter,
        }
    }

    pub fn cpus(&self) -> usize {
        self.fiq.len()
    }

    pub fn fiq(&self, id: usize) -> &Arc<CoreFiq> {
        &self.fiq[id]
    }

    /// Put core `id` in the state of a core that starts: its stored rows
    /// 0, no fast IPI pending or deferred.
    pub fn start_core(&self, id: usize) {
        self.stored[id].lock().fill(0);
        self.fiq[id].set(FIQ_FAST_IPI, false);
        self.deferred.lock()[id] = None;
    }

    /// Put every core and the machine's register in their reset state.
    pub fn reset(&self) {
        for id in 0..self.cpus() {
            self.start_core(id);
        }
        *self.ipi_cr.lock() = 0;
    }

    /// The core that a fast IPI request of core `from` names, if the
    /// machine has it.
    fn target(&self, from: usize, value: u64, global: bool) -> Option<usize> {
        let core = (value & 0xff) as usize;
        let cluster = if global {
            ((value >> 16) & 0xff) as usize
        } else {
            cluster(from)
        };
        let id = cluster * CORES_PER_CLUSTER + core;
        (core < CORES_PER_CLUSTER && id < self.cpus()).then_some(id)
    }

    fn request(&self, from: usize, value: u64, global: bool) {
        let Some(target) = self.target(from, value, global) else {
            log::debug!("apple: core {from} sent a fast IPI to no core: {value:#x}");
            return;
        };
        match (value >> 28) & 3 {
            KIND_RETRACT => self.deferred.lock()[target] = None,
            KIND_DEFERRED => {
                let wait = *self.ipi_cr.lock() & 0xffff;
                self.deferred.lock()[target] = Some((self.counter)() + wait);
            }
            _ => self.fiq[target].set(FIQ_FAST_IPI, true),
        }
    }

    /// Deliver each deferred request whose count has come.
    pub fn poll(&self) {
        let now = (self.counter)();
        let mut deferred = self.deferred.lock();
        for (target, due) in deferred.iter_mut().enumerate() {
            if due.is_some_and(|due| due <= now) {
                *due = None;
                self.fiq[target].set(FIQ_FAST_IPI, true);
            }
        }
    }

    /// The register hook of core `id`: `MRS` and `MSR` of the encodings
    /// that the core lacks a row for.
    pub fn register(
        &self,
        id: usize,
        state: &State,
        encoding: u16,
        write: Option<u64>,
    ) -> Option<u64> {
        if state.context.el == 0 {
            return None;
        }
        match encoding {
            IPI_RR_LOCAL | IPI_RR_GLOBAL => {
                if let Some(value) = write {
                    self.request(id, value, encoding == IPI_RR_GLOBAL);
                }
                Some(0)
            }
            IPI_SR => {
                if write.is_some_and(|value| value & 1 != 0) {
                    self.fiq[id].set(FIQ_FAST_IPI, false);
                }
                Some(u64::from(self.fiq[id].sources() & FIQ_FAST_IPI != 0))
            }
            IPI_CR => {
                let mut ipi_cr = self.ipi_cr.lock();
                if let Some(value) = write {
                    *ipi_cr = value;
                }
                Some(*ipi_cr)
            }
            _ => {
                let at = STORED.iter().position(|(_, row)| *row == encoding)?;
                let mut stored = self.stored[id].lock();
                if let Some(value) = write {
                    stored[at] = value;
                }
                Some(stored[at])
            }
        }
    }
}

#[cfg(test)]
mod tests;
