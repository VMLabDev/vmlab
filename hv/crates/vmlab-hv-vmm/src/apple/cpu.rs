//! The cores of the Apple M1 machine (phase asahi E2, H5, A2a, cards Z2
//! and Z3): the fast IPI, the FIQ line of each core with its sources, and
//! the Apple registers of the core in one of two sets, by the CPU model of
//! the machine (`cpu_model` of its description):
//!
//! - **`vmlab-v8.0`, the default** (card Z2, E2): the CPU of the bring-up,
//!   with the part number of an M1 core in `MIDR_EL1`, the affinity of an
//!   M1 core in `MPIDR_EL1`, and the Apple registers that m1n1 and Linux
//!   touch as stored rows from 0 on both core types ([`STORED`], M2). The
//!   CPU that a hypervisor shows its guest.
//! - **`apple-m1`** (card Z3, N2, C1, A1): a model per vCPU, Icestorm on
//!   the E cluster and Firestorm on the P cluster
//!   (`sysreg::APPLE_M1_ICESTORM`, `APPLE_M1_FIRESTORM`), and the 364
//!   readable vendor registers of the page "System Register Dumps"
//!   ([`super::rows::M1_ROWS`]) less the three of SPRR and GXF, which the
//!   core answers since card Z18 (`vmlab_hv_tcg_aarch64::gxf`, with
//!   `genter`, `gexit` and `at_as1elx`): each with its access, the
//!   value of its core type as its reset value, and undefined on the core
//!   type that lacks it. The fast IPI requests are write-only, as the page
//!   cannot read them. `IPI_CR_EL1` starts at the page's value. The Apple
//!   barrier `sdsb` (A5c) is the one Apple instruction ([`instruction`]).
//!
//! Each first access of the machine to an Apple register is a line of the
//! log at `info`, with its name and its direction: the registers that a
//! guest touches, read off a boot (U2).
//!
//! **The stop mode (phase macos-m1, P2, card MC4).** With a stop given
//! ([`Cores::set_stop`]) the machine stops at the first access to a vendor
//! encoding (`S3_<op1>_C11_*` and `S3_<op1>_C15_*`) that the core has no
//! row for, and at the first read of a row that nothing has written whose
//! reset value is marked D: vmlab-hv's own and not the page's
//! ([`RESET_D`], and every row of the CPU of the bring-up, whose rows start
//! at 0). The line names the encoding, the PC, the level with the guarded
//! flag, the direction and the value, and the stop ends the machine with
//! it as its error. The access itself is then undefined, as without the
//! mode.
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
//! - **The rows.** Each row reads what was last written to it, from its
//!   reset value at the start of the core, at EL1. At EL0 it is undefined.
//!   A write of a read-only row is undefined. An encoding outside the set
//!   is undefined, as before, and the CPU's log names it (R1).
//! - **The behaviour bits of A2 that the emulator cannot show.** m1n1 sets
//!   the bits of HID4 and EHID4 that disable the cache operations by
//!   address, and clears the bits of HID1 and EHID20 that make `SMC` trap
//!   to EL2. The emulator has no cache, so a `DC` by address does nothing
//!   with or without the bit. `apple-m1` has EL2 since card Z5, and m1n1
//!   leaves the `SMC` trap off, so no guest of this card would see it: both
//!   bits are stored (mark D). `SIQ_CFG_EL1` is stored: W1
//!   says that 3 stops the IRQs of the AICv2, and the M1's AIC is version 1
//!   (the page reads 3 there on both core types under m1n1).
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
//!   masks with `IMASK`), the fast IPI pending bit, and the physical and
//!   the virtual timer of EL2 (card Z5, E7), which a kernel at EL2 uses
//!   through the names of the EL0 timers. Under `apple-m1` the PMU's
//!   interrupt is the sixth source (card Z6, N13, [`super::pmu`]). The CPU
//!   of the bring-up keeps the PMU registers as stored rows.
//! - **`VM_TMR_FIQ_ENA_EL2` (A2b, card Z5).** Under `apple-m1` the two
//!   guest timers, those of EL1&0, reach the FIQ line only while their bit
//!   is set: bit 0 the virtual, bit 1 the physical (W4, `irq-apple-aic.c`).
//!   The row starts at the page's 3, so a kernel at EL1 gets its timer as
//!   before. Linux at EL2 clears both and takes its timer from the EL2
//!   timers. Mark E: Linux at EL2. `VM_TMR_LR_EL2` (not in the page) and
//!   bit 20 of `HACR_EL2`, which W1 names beside it, are not built: no
//!   guest of this card uses them (mark D). The CPU of the bring-up has no
//!   EL2, and its guest timers always reach the line.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use parking_lot::Mutex;
use vmlab_hv_devices::IrqLine;
use vmlab_hv_tcg_aarch64::sysreg::{self, CpuModel, encoding};
use vmlab_hv_tcg_aarch64::state::UNCOUNTED;
use vmlab_hv_tcg_aarch64::{State, amx};

use super::pmu;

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

/// The model of CPU `id` under `apple-m1`: the type of its core.
pub fn model(id: usize) -> &'static CpuModel {
    if cluster(id) == 0 {
        &sysreg::APPLE_M1_ICESTORM
    } else {
        &sysreg::APPLE_M1_FIRESTORM
    }
}

/// The CPU models of an Apple machine (`cpu_model` of its description).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Model {
    /// `vmlab-v8.0` with the identity of an M1 core and [`STORED`] (Z2).
    Bringup,
    /// `apple-m1` (Z3).
    AppleM1,
}

impl Model {
    /// The model that `cpu_model` names, `None` for one of no Apple
    /// machine.
    pub fn named(name: Option<&str>) -> Option<Self> {
        match name {
            None | Some("vmlab-v8.0") => Some(Self::Bringup),
            Some("apple-m1") => Some(Self::AppleM1),
            Some(_) => None,
        }
    }

    /// The model of CPU `id`.
    pub fn cpu(self, id: usize) -> &'static CpuModel {
        match self {
            Self::Bringup => &sysreg::V8_0,
            Self::AppleM1 => model(id),
        }
    }
}

/// The access of an Apple register at EL1 and above.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Rw,
    Ro,
    Wo,
}

/// One Apple register of a set: its value on each core type, `None` where
/// the type lacks it.
#[derive(Clone, Copy, Debug)]
pub struct AppleRow {
    pub name: &'static str,
    pub encoding: u16,
    pub access: Access,
    pub icestorm: Option<u64>,
    pub firestorm: Option<u64>,
}

/// The Apple instructions of `apple-m1` (A5): `sdsb` in its four forms
/// (W1 "Apple Proprietary Instructions"), a barrier, which the emulator
/// runs as `SB` runs: it goes on at the next instruction. Every other word
/// of the Apple range stays undefined: `AIDR_EL1` says so for `MUL53`
/// (A5e). `genter`, `gexit` and `at_as1elx` (card Z18, `gxf`), the matrix
/// instructions (A5f, card #2974, `amx`) and the page compression (A5d,
/// card #3485, `wkdm`) are the core's on `apple-m1`, which runs them before
/// it asks this hook; on the CPU of the bring-up they stay undefined.
pub fn instruction(_state: &mut State, word: u32) -> bool {
    matches!(word, 0x0020_1460..=0x0020_1463)
}

/// Give the state of CPU `id` the identity of its M1 core.
pub fn identify(state: &mut State, id: usize) {
    use vmlab_hv_tcg_aarch64::sysreg::reg;
    let mpidr = &mut state.system.regs[reg::MPIDR_EL1];
    *mpidr = (*mpidr & !0xff_ffff) | affinity(id);
    state.system.regs[sysreg::index("MIDR_EL1")] = midr(id);
    // iBoot hands its next stage FP and AdvSIMD on at EL2: m1n1 v1.9.9 never
    // writes CPTR_EL2, and its `get_core_counts` (`kboot_gpu.c`, reached
    // when the ADT has an `sgx`, card GZ2) counts the cores with `cnt`.
    // CPTR_EL2.FPEN = 3, in the layout with E2H set.
    if state.has_el2() {
        state.system.regs[reg::CPTR_EL2] |= 3 << 20;
        state.refresh();
    }
}

const fn row(op1: u16, crn: u16, crm: u16, op2: u16) -> u16 {
    encoding(3, op1, crn, crm, op2)
}

pub const IPI_RR_LOCAL: u16 = row(5, 15, 0, 0);
pub const IPI_RR_GLOBAL: u16 = row(5, 15, 0, 1);
pub const IPI_SR: u16 = row(5, 15, 1, 1);
pub const IPI_CR: u16 = row(5, 15, 3, 1);

/// The Apple registers of the bring-up CPU of card Z2 (M2): those that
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

/// The FIQ sources of a core: the physical and the virtual timer of EL1&0
/// (the guest timers), the fast IPI, and the two timers of EL2 (card Z5).
pub const FIQ_TIMER_PHYSICAL: u32 = 1 << 0;
pub const FIQ_TIMER_VIRTUAL: u32 = 1 << 1;
pub const FIQ_FAST_IPI: u32 = 1 << 2;
pub const FIQ_TIMER_HYP_PHYSICAL: u32 = 1 << 3;
pub const FIQ_TIMER_HYP_VIRTUAL: u32 = 1 << 4;
/// The core PMU's interrupt (card Z6, N13).
pub const FIQ_PMU: u32 = 1 << 5;

/// `VM_TMR_FIQ_ENA_EL2` (A2b): bit 0 lets the virtual guest timer raise the
/// FIQ, bit 1 the physical one (W4, `irq-apple-aic.c`).
pub const VM_TMR_FIQ_ENA: u16 = row(5, 15, 1, 3);
/// `ICH_VTR_EL2`, which Linux 7.3 reads at EL2 on an M1 core, which it
/// counts among the cores with the GICv3 virtualization registers, to see
/// whether `ICH_HCR_EL2` can trap `ICV_DIR_EL1` (`can_trap_icv_dir_el1`
/// of `cpufeature.c`, card Z12). It reads 0: no `TDS` (mark D, no open
/// text gives the M1's value).
pub const ICH_VTR: u16 = row(4, 12, 11, 1);
/// `CNTVCT_ALIAS_EL0` (`S3_4_C15_C10_6`), under `apple-m1` the machine's
/// counter as `CNTVCT_EL0` reads it: `CNTVOFF_EL2` behind outside the
/// regime of EL2, read-only, at EL1 and EL2 (mark TR, card MC6). The
/// source: m1n1's name for the encoding (W2, `src/cpu_regs.h`) says it is
/// an alias of `CNTVCT_EL0`; the kernel of macOS 13.5 takes it as a time
/// and panicked on the page's frozen value (`MS1-REPORT.md`, MS1b); the
/// operator's answer to Q4 (O1). The row of the page keeps its place in
/// [`super::rows::M1_ROWS`], and its stored value is never read.
///
/// At EL0 it reads too, under the bit that opens `CNTVCT_EL0` to EL0:
/// EL0VCTEN of `CNTKCTL_EL1`, or of `CNTHCTL_EL2` in the regime of EL2
/// (phase macos-m1, card #2780, stop Y11). The published XNU says both
/// halves: its `mach_absolute_time` for a program reads this encoding
/// under the name `ACNTVCT_EL0` where the kernel's shared page says
/// `USER_TIMEBASE_NOSPEC_APPLE` (`libsyscall/wrappers/mach_absolute_time.s`,
/// `osfmk/arm64/machine_routines.c`: `user_timebase_type`, `HAS_ACNTVCT`),
/// and the kernel opens the timebase to EL0 with the two counter bits of
/// `CNTKCTL_EL1` (`fiq_context_init` there). That the alias follows the
/// bit of the virtual counter is ours (D): no open text gives the alias a
/// control of its own. With the bit clear the read is undefined, as before.
pub const CNTVCT_ALIAS: u16 = row(4, 15, 10, 6);
/// EL0VCTEN of `CNTKCTL_EL1`, and of `CNTHCTL_EL2` in the regime of EL2
/// as `State::cntkctl` gives it.
const CNTKCTL_EL0VCTEN: u64 = 1 << 1;
const VM_TMR_FIQ_ENABLE_V: u64 = 1 << 0;
const VM_TMR_FIQ_ENABLE_P: u64 = 1 << 1;

/// The FIQ sources that `VM_TMR_FIQ_ENA_EL2` of `value` lets through.
fn fiq_mask(value: u64) -> u32 {
    let mut mask = !(FIQ_TIMER_PHYSICAL | FIQ_TIMER_VIRTUAL);
    if value & VM_TMR_FIQ_ENABLE_V != 0 {
        mask |= FIQ_TIMER_VIRTUAL;
    }
    if value & VM_TMR_FIQ_ENABLE_P != 0 {
        mask |= FIQ_TIMER_PHYSICAL;
    }
    mask
}

/// The FIQ line of one core, the levels of its sources, and the sources
/// that reach the line (A2b: the guest timers only while
/// `VM_TMR_FIQ_ENA_EL2` lets them).
pub struct CoreFiq {
    /// The levels of the sources, and the mask of those that reach the
    /// line.
    sources: Mutex<(u32, u32)>,
    line: Arc<dyn IrqLine>,
}

impl CoreFiq {
    pub fn new(line: Arc<dyn IrqLine>) -> Self {
        line.set_level(false);
        Self {
            sources: Mutex::new((0, u32::MAX)),
            line,
        }
    }

    /// Change the levels or the mask, and the line to whether a source that
    /// reaches it is high.
    fn update(&self, change: impl FnOnce(&mut (u32, u32))) {
        let mut sources = self.sources.lock();
        let before = sources.0 & sources.1 != 0;
        change(&mut sources);
        let after = sources.0 & sources.1 != 0;
        if before != after {
            self.line.set_level(after);
        }
    }

    /// Set the level of `source`.
    pub fn set(&self, source: u32, high: bool) {
        self.update(|(levels, _)| {
            if high {
                *levels |= source;
            } else {
                *levels &= !source;
            }
        });
    }

    /// Let the sources of `mask` reach the line, and no others.
    pub fn set_mask(&self, mask: u32) {
        self.update(|(_, current)| *current = mask);
    }

    /// The levels of the sources, whether they reach the line or not.
    pub fn sources(&self) -> u32 {
        self.sources.lock().0
    }

    /// The sources that reach the line.
    pub fn mask(&self) -> u32 {
        self.sources.lock().1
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

/// The rows whose reset value is vmlab-hv's own under `apple-m1` (mark D),
/// which the stop mode stops at when they are read before any write (P2):
/// `ICH_VTR_EL2`, which reads 0 with no open text for the M1's value, and
/// the rows of [`super::trace_rows::TRACE_ROWS`] (mark TR) whose first
/// read the trace has not shown yet.
pub const RESET_D: &[u16] = &[ICH_VTR];

/// What the stop mode calls with its line (P2): it ends the machine.
pub type Stop = Arc<dyn Fn(String) + Send + Sync>;

/// Whether `encoding` is in the space of the implementation: op0 3 with
/// CRn 11 or 15.
pub fn vendor(encoding: u16) -> bool {
    encoding >> 14 == 3 && matches!((encoding >> 7) & 0xf, 11 | 15)
}

/// `S3_<op1>_C<n>_C<m>_<op2>`, the name of an encoding.
pub fn encoding_name(encoding: u16) -> String {
    format!(
        "S{}_{}_C{}_C{}_{}",
        encoding >> 14,
        (encoding >> 11) & 7,
        (encoding >> 7) & 0xf,
        (encoding >> 3) & 0xf,
        encoding & 7
    )
}

/// The Apple registers of one core: its rows by encoding, and their values.
struct CoreRows {
    /// Encoding, access, name and reset value, sorted by the encoding.
    rows: Vec<(u16, Access, &'static str, u64)>,
    values: Vec<u64>,
    /// Each row has been written since the core started (P2).
    written: Vec<bool>,
    /// The slots of the PMU registers under `apple-m1` (card Z6).
    pmu: Option<pmu::Slots>,
    /// The instruction count of the core at which the counters hold their
    /// values: `None` until the core is next seen, after a start or a
    /// restore.
    pmu_base: Option<u64>,
    /// The instruction count at which the next overflow that interrupts is
    /// due.
    pmu_deadline: Option<u64>,
}

impl CoreRows {
    fn new(model: Model, id: usize) -> Self {
        let mut rows: Vec<(u16, Access, &'static str, u64)> = match model {
            Model::Bringup => STORED
                .iter()
                .map(|(name, row)| (*row, Access::Rw, *name, 0))
                .collect(),
            Model::AppleM1 => super::rows::M1_ROWS
                .iter()
                // The rows that rest on a trace of macOS (P2, mark TR).
                .chain(super::trace_rows::TRACE_ROWS)
                // SPRR and GXF are the core's (card Z18).
                .filter(|row| !vmlab_hv_tcg_aarch64::gxf::owns(row.encoding))
                .filter_map(|row| {
                    let value = if cluster(id) == 0 {
                        row.icestorm
                    } else {
                        row.firestorm
                    };
                    value.map(|value| (row.encoding, row.access, row.name, value))
                })
                .collect(),
        };
        rows.sort_by_key(|row| row.0);
        let values = rows.iter().map(|row| row.3).collect();
        let written = vec![false; rows.len()];
        let slot = |encoding: u16| rows.binary_search_by_key(&encoding, |row| row.0).ok();
        let pmu = match model {
            Model::Bringup => None,
            Model::AppleM1 => {
                let slots: Option<Vec<usize>> = pmu::REGISTERS.iter().map(|e| slot(*e)).collect();
                slots.map(|slots| pmu::Slots(slots.try_into().expect("the PMU registers")))
            }
        };
        Self {
            rows,
            values,
            written,
            pmu,
            pmu_base: None,
            pmu_deadline: None,
        }
    }

    fn reset(&mut self) {
        for (value, row) in self.values.iter_mut().zip(&self.rows) {
            *value = row.3;
        }
        self.written.fill(false);
        self.pmu_base = None;
        self.pmu_deadline = None;
    }

    /// The value of a counter of the PMU that stands still, which needs no
    /// count of the instructions (card #3784). `None`: it counts now, or
    /// `encoding` is no counter.
    fn standing(&mut self, encoding: u16) -> Option<u64> {
        let n = pmu::PMC.iter().position(|e| *e == encoding)?;
        let registers = pmu::Registers {
            slots: self.pmu?,
            values: &mut self.values,
        };
        (!registers.counting(n)).then(|| registers.counter(n))
    }

    /// Bring the counters to the instruction count `now` of the core, and
    /// work out the next overflow. `Some`: the level of the PMU's FIQ
    /// source, under `apple-m1`.
    fn pmu_advance(&mut self, now: u64) -> Option<bool> {
        let slots = self.pmu?;
        let mut registers = pmu::Registers {
            values: &mut self.values,
            slots,
        };
        if let Some(base) = self.pmu_base {
            registers.count(now.saturating_sub(base));
        }
        self.pmu_base = Some(now);
        self.pmu_deadline = registers
            .next_overflow()
            .map(|left| now.saturating_add(left));
        Some(registers.fiq())
    }
}

/// The value of `IPI_CR_EL1` at a reset: the page's under `apple-m1`.
fn ipi_cr_reset(model: Model) -> u64 {
    match model {
        Model::Bringup => 0,
        Model::AppleM1 => super::rows::M1_ROWS
            .iter()
            .find(|row| row.encoding == IPI_CR)
            .and_then(|row| row.icestorm)
            .unwrap_or(0),
    }
}

/// The cores of the machine: their FIQ lines, the fast IPI and the Apple
/// registers. Shared by the register hooks of every vCPU and the machine.
pub struct Cores {
    model: Model,
    fiq: Vec<Arc<CoreFiq>>,
    rows: Vec<Mutex<CoreRows>>,
    /// `IPI_CR_EL1`, one register for the machine (W1: "global").
    ipi_cr: Mutex<u64>,
    /// The deferred request that waits for each core: the count of the
    /// machine's counter at which it arrives.
    deferred: Mutex<Vec<Option<u64>>>,
    /// The machine's 24 MHz counter now.
    counter: Arc<dyn Fn() -> u64 + Send + Sync>,
    /// The Apple registers that the machine has accessed, with the
    /// direction (U2): each is logged once.
    touched: Mutex<BTreeSet<(u16, bool)>>,
    /// What ends the slice that each core runs, so that it takes a new
    /// deadline of its PMU (card Z6).
    leave: Vec<Mutex<Option<Leave>>>,
    /// What raises an SError on each core (card Z22, N29).
    serror: Vec<Mutex<Option<Leave>>>,
    /// The stop mode (P2): what ends the machine, and whether it has.
    stop: Mutex<Option<Stop>>,
    stopped: AtomicBool,
    /// Whether each core lost its state in a `WFI` and has run nothing
    /// since (card #3095).
    down: Vec<AtomicBool>,
}

/// What ends the slice that a vCPU runs, or raises an SError on it.
pub type Leave = Arc<dyn Fn() + Send + Sync>;

/// `APCTL_EL1` (W1 "System Registers": bit 0 "Apple Mode"; XNU
/// 6153.141.1 `osfmk/arm64/proc_reg.h`, `APCTL_EL1_AppleMode`), the
/// control of Apple's pointer authentication. Under `apple-m1` its bit 0
/// decides what SCTLR's EnIA, EnIB, EnDA and EnDB enable (phase macos-m1, card
/// #2836, S27): see [`Cores::hook`]. Its other bits are stored.
pub const APCTL: u16 = vmlab_hv_tcg_aarch64::stored::APCTL;
/// The registers of this file that the thunk of compiled code reads
/// (`Hooks::thunk_reads`, card #3123), of those that a login of macOS reads
/// most: the counter alias, `APCTL` (until compiled code has it, see
/// [`Cores::hook`]), and five rows S3_7_C15_C<n>_3 that only store a value.
/// Those that macOS 27.3.1 reads most beside them (card #3784): five more
/// rows that only store one, two registers of AMX, which the core answers
/// from its state, and `IPI_SR_EL1`, a level of the machine. None needs the
/// count of the instructions, as the two fixed counters of the PMU do. The
/// other eight, `PMC2` to `PMC9`, need it only while they count: the thunk
/// reads one that stands still ([`CoreRows::standing`]).
pub const THUNK_READS: [u16; 23] = [
    CNTVCT_ALIAS,
    APCTL,
    row(7, 15, 0, 3),
    row(7, 15, 1, 3),
    row(7, 15, 2, 3),
    row(7, 15, 4, 3),
    row(7, 15, 6, 3),
    row(7, 15, 1, 1),
    row(1, 15, 8, 3),
    row(1, 15, 9, 3),
    row(1, 15, 10, 3),
    row(1, 15, 11, 3),
    amx::STATE_T,
    amx::CTL_EL1,
    IPI_SR,
    pmu::PMC[2],
    pmu::PMC[3],
    pmu::PMC[4],
    pmu::PMC[5],
    pmu::PMC[6],
    pmu::PMC[7],
    pmu::PMC[8],
    pmu::PMC[9],
];
/// Those that the thunk writes (`Hooks::thunk_writes`, card #3784): `APCTL`,
/// whose write changes the keys that the context of a block names, a row
/// that only stores a value, and `IPI_SR_EL1`, whose write lowers the line of
/// its core. The thunk looks at the line and at the context after it. No
/// register of the PMU: a write of one can end the slice for a new deadline.
pub const THUNK_WRITES: [u16; 3] = [APCTL, row(5, 15, 10, 1), IPI_SR];
pub const APCTL_APPLE_MODE: u64 = 1 << 0;

/// The registers of AMX (card #2974).
const AMX_REGISTERS: [u16; 4] = [amx::STATE_T, amx::CTL_EL1, amx::CTL_EL12, amx::CTL_EL2];

/// The control registers of AMX for EL1 and EL2 that core `id` had in a
/// snapshot from before card #2974, from the section of the cores: a stored
/// row for each name then. The guests of such a snapshot wrote the `_EL1`
/// name at EL2, which reaches the EL2 copy.
pub fn amx_controls(section: &[u8], id: usize) -> Option<[u64; 2]> {
    let saved: SavedCores = serde_json::from_slice(section).ok()?;
    let rows = saved.rows.get(id)?;
    let value = |encoding| rows.iter().find(|row| row.0 == encoding).map(|row| row.1);
    Some([value(amx::CTL_EL12)?, value(amx::CTL_EL1)?])
}

/// `CYC_OVRD` (A2c, W1 "System Registers"): bits 25:24 say whether the core
/// may power down in `WFI`, 3 forcing it down, and bit 0 disables the
/// return from it, the state retention (card Z22, N28).
pub const CYC_OVRD: u16 = row(5, 15, 5, 0);
const CYC_OVRD_WFI_MODE_SHIFT: u32 = 24;
const CYC_OVRD_WFI_DOWN: u64 = 3;
const CYC_OVRD_DISABLE_WFI_RET: u64 = 1 << 0;

/// The L2 error registers (W1 "System Registers", card Z22, N29): one set
/// for the cluster on the chip, written to each core of the cluster here.
pub const L2C_ERR_STS: u16 = row(3, 15, 8, 0);
pub const L2C_ERR_ADR: u16 = row(3, 15, 9, 0);
pub const L2C_ERR_INF: u16 = row(3, 15, 10, 0);
/// `L2C_ERR_STS`: bit 1 a fault while another is pending, bit 7 an access
/// fault (an unmapped physical address), bit 39 the SError of an error,
/// and bit 56 makes the two fault bits clear on a write of 1.
pub const L2C_ERR_STS_RECURSIVE: u64 = 1 << 1;
pub const L2C_ERR_STS_ACCESS: u64 = 1 << 7;
pub const L2C_ERR_STS_SERROR: u64 = 1 << 39;
pub const L2C_ERR_STS_W1C: u64 = 1 << 56;
const L2C_ERR_STS_FAULTS: u64 = L2C_ERR_STS_RECURSIVE | L2C_ERR_STS_ACCESS;
/// `L2C_ERR_ADR`: the physical address in the low bits, the kind of the
/// access in bits 57:55 (5 a data write, 6 a data read) and the core in
/// its cluster in bits 62:61.
const L2C_ERR_ADR_ADDRESS: u64 = (1 << 42) - 1;
const L2C_ERR_ADR_WRITE: u64 = 5 << 55;
const L2C_ERR_ADR_READ: u64 = 6 << 55;
const L2C_ERR_ADR_CORE_SHIFT: u32 = 61;
/// `L2C_ERR_INF` of an access to unmapped space, in either direction.
const L2C_ERR_INF_UNMAPPED: u64 = 1;

impl Cores {
    /// The cores of the bring-up CPU of card Z2.
    pub fn new(fiq: Vec<Arc<CoreFiq>>, counter: Arc<dyn Fn() -> u64 + Send + Sync>) -> Self {
        Self::with_model(Model::Bringup, fiq, counter)
    }

    pub fn with_model(
        model: Model,
        fiq: Vec<Arc<CoreFiq>>,
        counter: Arc<dyn Fn() -> u64 + Send + Sync>,
    ) -> Self {
        let cpus = fiq.len();
        assert!((1..=MAX_CPUS).contains(&cpus));
        Self {
            model,
            fiq,
            rows: (0..cpus)
                .map(|id| Mutex::new(CoreRows::new(model, id)))
                .collect(),
            ipi_cr: Mutex::new(ipi_cr_reset(model)),
            deferred: Mutex::new(vec![None; cpus]),
            counter,
            touched: Mutex::new(BTreeSet::new()),
            leave: (0..cpus).map(|_| Mutex::new(None)).collect(),
            serror: (0..cpus).map(|_| Mutex::new(None)).collect(),
            stop: Mutex::new(None),
            stopped: AtomicBool::new(false),
            down: (0..cpus).map(|_| AtomicBool::new(false)).collect(),
        }
    }

    /// Turn the stop mode on (P2): `stop` ends the machine with the line of
    /// the first access it stops at.
    pub fn set_stop(&self, stop: Stop) {
        *self.stop.lock() = Some(stop);
    }

    /// Whether core `id` has a row for `encoding`, behaviour or stored.
    fn has_row(&self, id: usize, encoding: u16) -> bool {
        matches!(
            encoding,
            IPI_RR_LOCAL | IPI_RR_GLOBAL | IPI_SR | IPI_CR | ICH_VTR
        ) || self.rows[id]
            .lock()
            .rows
            .binary_search_by_key(&encoding, |row| row.0)
            .is_ok()
    }

    /// Whether the reset value of the row `encoding` is marked D (P2).
    fn reset_d(&self, encoding: u16) -> bool {
        self.model == Model::Bringup
            || RESET_D.contains(&encoding)
            || super::trace_rows::reset_d(encoding)
    }

    /// Stop the machine at an access of core `id`, in the stop mode (P2):
    /// once, with a line that names it. `value` is what the access wrote,
    /// or what it would read.
    #[allow(clippy::too_many_arguments)]
    fn stop_at(
        &self,
        id: usize,
        state: &State,
        name: &str,
        encoding: u16,
        write: bool,
        value: Option<u64>,
        why: &str,
    ) {
        let Some(stop) = self.stop.lock().clone() else {
            return;
        };
        if self.stopped.swap(true, Ordering::SeqCst) {
            return;
        }
        let line = format!(
            "apple: P2 stop: core {id} {} {name} ({}) at pc {:#x}, EL{}{}, {}: {why}",
            if write { "writes" } else { "reads" },
            encoding_name(encoding),
            state.pc(),
            state.context.el,
            if state.gxf.guarded { " guarded" } else { "" },
            match value {
                Some(value) => format!("value {value:#x}"),
                None => "no value".into(),
            },
        );
        log::error!("{line}");
        stop(line);
    }

    /// Give core `id` what raises an SError on it (card Z22).
    pub fn set_serror(&self, id: usize, raise: Leave) {
        *self.serror[id].lock() = Some(raise);
    }

    /// The value of the Apple register `encoding` of core `id`, if it has
    /// a row for it.
    pub fn value(&self, id: usize, encoding: u16) -> Option<u64> {
        let rows = self.rows[id].lock();
        let at = rows
            .rows
            .binary_search_by_key(&encoding, |row| row.0)
            .ok()?;
        Some(rows.values[at])
    }

    fn set_value(&self, id: usize, encoding: u16, value: u64) {
        let mut rows = self.rows[id].lock();
        if let Ok(at) = rows.rows.binary_search_by_key(&encoding, |row| row.0) {
            rows.values[at] = value;
        }
    }

    /// The cores of the cluster of core `id` that the machine has.
    fn cluster_cores(&self, id: usize) -> std::ops::Range<usize> {
        let first = cluster(id) * CORES_PER_CLUSTER;
        first..(first + CORES_PER_CLUSTER).min(self.cpus())
    }

    /// Whether a `WFI` of core `id` that waits loses the state of the core,
    /// which then starts at its reset address when it wakes (card Z22,
    /// N28): under `apple-m1`, with `CYC_OVRD` forcing the power down and
    /// the return disabled. m1n1 forces it down around its own `WFI` with
    /// the retention on (`deep_wfi` of `src/utils.c`), which returns.
    pub fn loses_state_in_wfi(&self, id: usize) -> bool {
        self.model == Model::AppleM1
            && self.value(id, CYC_OVRD).is_some_and(|value| {
                value >> CYC_OVRD_WFI_MODE_SHIFT & 3 == CYC_OVRD_WFI_DOWN
                    && value & CYC_OVRD_DISABLE_WFI_RET != 0
            })
    }

    /// Core `id` lost its state in a `WFI` (card #3095).
    pub fn set_down(&self, id: usize) {
        self.down[id].store(true, Ordering::SeqCst);
    }

    /// Whether core `id` is down for a sleep of the chip (card #3095): it
    /// lost its state, or it asked for that and an interrupt that is
    /// pending keeps ending its `WFI`, which the sleep does not wait for.
    pub fn is_down(&self, id: usize) -> bool {
        self.down[id].load(Ordering::SeqCst) || self.loses_state_in_wfi(id)
    }

    /// Core `id` read or wrote `address`, where the M1 decodes nothing
    /// (card Z22, N29): under `apple-m1` the L2 error registers of its
    /// cluster take the fault, the access fault bit, the recursive bit
    /// where one was pending, the address with the kind and the core, and
    /// the information 1; and with the SError bit of `L2C_ERR_STS` set, as
    /// the chip comes from iBoot (the page's value), the core takes an
    /// SError. The access itself reads 0 and its write is lost.
    pub fn unmapped(&self, id: usize, address: u64, write: bool) {
        if self.model != Model::AppleM1 || id >= self.cpus() {
            return;
        }
        let kind = if write {
            L2C_ERR_ADR_WRITE
        } else {
            L2C_ERR_ADR_READ
        };
        let adr =
            address & L2C_ERR_ADR_ADDRESS | kind | (core(id) as u64) << L2C_ERR_ADR_CORE_SHIFT;
        for other in self.cluster_cores(id) {
            let Some(mut sts) = self.value(other, L2C_ERR_STS) else {
                continue;
            };
            if sts & L2C_ERR_STS_ACCESS != 0 {
                sts |= L2C_ERR_STS_RECURSIVE;
            }
            self.set_value(other, L2C_ERR_STS, sts | L2C_ERR_STS_ACCESS);
            self.set_value(other, L2C_ERR_ADR, adr);
            self.set_value(other, L2C_ERR_INF, L2C_ERR_INF_UNMAPPED);
        }
        let enabled = self
            .value(id, L2C_ERR_STS)
            .is_some_and(|sts| sts & L2C_ERR_STS_SERROR != 0);
        if enabled && let Some(raise) = self.serror[id].lock().as_ref() {
            raise();
        }
    }

    /// Give core `id` what ends the slice that it runs (card Z6).
    pub fn set_leave(&self, id: usize, leave: Leave) {
        *self.leave[id].lock() = Some(leave);
    }

    /// The instruction count of core `id` at which its PMU wants the slice
    /// to end: the next overflow that interrupts (card Z6).
    pub fn pmu_deadline(&self, id: usize) -> Option<u64> {
        self.rows[id].lock().pmu_deadline
    }

    /// Core `id` has run `instructions` instructions: its counters count
    /// them, and an overflow that interrupts raises the FIQ (card Z6).
    pub fn pmu_ran(&self, id: usize, instructions: u64) {
        let fiq = self.rows[id].lock().pmu_advance(instructions);
        if let Some(fiq) = fiq {
            self.fiq[id].set(FIQ_PMU, fiq);
        }
    }

    pub fn model(&self) -> Model {
        self.model
    }

    pub fn cpus(&self) -> usize {
        self.fiq.len()
    }

    pub fn fiq(&self, id: usize) -> &Arc<CoreFiq> {
        &self.fiq[id]
    }

    /// Put core `id` in the state of a core that starts: its rows at their
    /// reset values, no fast IPI pending or deferred.
    pub fn start_core(&self, id: usize) {
        self.down[id].store(false, Ordering::SeqCst);
        self.rows[id].lock().reset();
        self.fiq[id].set(FIQ_FAST_IPI, false);
        self.fiq[id].set(FIQ_PMU, false);
        self.apply_fiq_mask(id);
        self.deferred.lock()[id] = None;
    }

    /// Give the FIQ line of core `id` the mask of its `VM_TMR_FIQ_ENA_EL2`
    /// (A2b). Under `apple-m1` only: the CPU of the bring-up has no EL2, and
    /// its guest timers always reach the line.
    fn apply_fiq_mask(&self, id: usize) {
        let mask = match self.model {
            Model::Bringup => u32::MAX,
            Model::AppleM1 => {
                let rows = self.rows[id].lock();
                let value = rows
                    .rows
                    .binary_search_by_key(&VM_TMR_FIQ_ENA, |row| row.0)
                    .map_or(0, |at| rows.values[at]);
                fiq_mask(value)
            }
        };
        self.fiq[id].set_mask(mask);
    }

    /// Put every core and the machine's register in their reset state.
    pub fn reset(&self) {
        for id in 0..self.cpus() {
            self.start_core(id);
        }
        *self.ipi_cr.lock() = ipi_cr_reset(self.model);
    }

    /// The Apple registers that core `id` has: name, encoding, access and
    /// reset value, by the encoding.
    pub fn rows(&self, id: usize) -> Vec<(&'static str, u16, Access, u64)> {
        self.rows[id]
            .lock()
            .rows
            .iter()
            .map(|(encoding, access, name, reset)| (*name, *encoding, *access, *reset))
            .collect()
    }

    /// Log the first access of the machine to `name` in each direction.
    fn touch(&self, id: usize, name: &str, encoding: u16, write: bool) {
        if self.touched.lock().insert((encoding, write)) {
            log::info!(
                "apple: core {id} {} {name} first",
                if write { "writes" } else { "reads" }
            );
        }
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

    /// The register hook of core `id` as the machine gives it to the CPU:
    /// [`Self::register`], and what a write changes in the CPU itself.
    ///
    /// **The Apple mode of pointer authentication (card #2836, S27).** A
    /// write of `APCTL_EL1` under `apple-m1` gives the CPU its bit 0: while
    /// it is set, SCTLR's EnIA, EnIB, EnDA and EnDB enable their keys at
    /// EL0 alone, and above EL0 the four keys are on
    /// (`State::pac_el0_enables`). XNU 6153.141.1 says so for the chips
    /// with `APSTS_EL1`, which the M1 is one of: it sets the mode at the
    /// start of each core (`osfmk/arm64/start.s`), and the code that
    /// clears the three bits at a return to a user thread without them and
    /// sets them at the entry from EL0 is compiled out there
    /// (`osfmk/arm64/locore.s`, the condition `!(__APCFG_SUPPORTED__ ||
    /// __APSTS_SUPPORTED__)`): the kernel changes the bits where it
    /// switches the user address space and runs on. macOS 13.5 does that
    /// from its guarded level and checks a pointer with the key DA right
    /// after it (MC6-REPORT.md, MC12k). Mark D: that the mode makes the
    /// four keys on above EL0 where SCTLR never enabled them; no guest is
    /// known to tell. EnIB is one of the four since card #3408 (G1861): the
    /// page table monitor of macOS 27.3.1 clears it with the other three
    /// for a user address space, and then returns to an address that it
    /// signed before (TR, a boot on our model).
    /// Without the mode, as m1n1 and Linux leave it, SCTLR's bits enable
    /// every level, as the architecture says. Which key the kernel level
    /// and EL0 compute with (the kernel key, bits 1 and 4) is not
    /// modelled: both levels use the keys of the architecture's registers.
    pub fn hook(
        &self,
        id: usize,
        state: &mut State,
        encoding: u16,
        write: Option<u64>,
    ) -> Option<u64> {
        let read = self.register(id, state, encoding, write)?;
        // The registers of AMX are the core's (card #2974): the row keeps
        // what was written, for the log and a snapshot, and the core
        // answers.
        if self.model == Model::AppleM1 && AMX_REGISTERS.contains(&encoding) {
            return amx::access(state, encoding, write);
        }
        if self.model == Model::AppleM1 && encoding == APCTL {
            // Compiled code reads the register from the state from now on
            // (card #3123).
            state.set_apctl(read);
            if write.is_some() {
                state.pac_el0_enables = read & APCTL_APPLE_MODE != 0;
                state.refresh_pac();
            }
        }
        Some(read)
    }

    /// `MRS` and `MSR` of core `id` of the encodings that the core lacks a
    /// row for.
    pub fn register(
        &self,
        id: usize,
        state: &State,
        encoding: u16,
        write: Option<u64>,
    ) -> Option<u64> {
        if self.stop.lock().is_some() && vendor(encoding) && !self.has_row(id, encoding) {
            self.stop_at(
                id,
                state,
                &encoding_name(encoding),
                encoding,
                write.is_some(),
                write,
                "a vendor encoding with no row",
            );
        }
        // EL0 has one of these names: the counter alias, where the kernel
        // lets EL0 read the virtual counter (see `CNTVCT_ALIAS`).
        let el0_counter = encoding == CNTVCT_ALIAS
            && self.model == Model::AppleM1
            && state.cntkctl() & CNTKCTL_EL0VCTEN != 0;
        if state.context.el == 0 && !el0_counter {
            return None;
        }
        match encoding {
            IPI_RR_LOCAL | IPI_RR_GLOBAL => {
                let value = write?;
                self.touch(id, ipi_name(encoding), encoding, true);
                self.request(id, value, encoding == IPI_RR_GLOBAL);
                Some(0)
            }
            IPI_SR => {
                self.touch(id, "IPI_SR_EL1", encoding, write.is_some());
                if write.is_some_and(|value| value & 1 != 0) {
                    self.fiq[id].set(FIQ_FAST_IPI, false);
                }
                Some(u64::from(self.fiq[id].sources() & FIQ_FAST_IPI != 0))
            }
            ICH_VTR if state.context.el == 2 && write.is_none() => {
                self.touch(id, "ICH_VTR_EL2", encoding, false);
                // A row that nothing writes: its read is always the first.
                self.stop_at(
                    id,
                    state,
                    "ICH_VTR_EL2",
                    encoding,
                    false,
                    Some(0),
                    "a read of a row that nothing wrote, whose reset value is marked D",
                );
                Some(0)
            }
            CNTVCT_ALIAS if self.model == Model::AppleM1 => {
                // Read-only: a write is undefined, as for a stored `Ro` row.
                if write.is_some() {
                    return None;
                }
                self.touch(id, "CNTVCT_ALIAS_EL0", encoding, false);
                let count = (self.counter)();
                Some(if state.host() {
                    count
                } else {
                    count.wrapping_sub(state.virtual_offset())
                })
            }
            IPI_CR => {
                self.touch(id, "IPI_CR_EL1", encoding, write.is_some());
                let mut ipi_cr = self.ipi_cr.lock();
                if let Some(value) = write {
                    *ipi_cr = value;
                }
                Some(*ipi_cr)
            }
            _ => {
                let mut rows = self.rows[id].lock();
                let at = rows
                    .rows
                    .binary_search_by_key(&encoding, |row| row.0)
                    .ok()?;
                let (_, access, name, _) = rows.rows[at];
                match (access, write) {
                    (Access::Ro, Some(_)) | (Access::Wo, None) => return None,
                    _ => {}
                }
                self.touch(id, name, encoding, write.is_some());
                if write.is_some() {
                    rows.written[at] = true;
                } else if !rows.written[at] && self.reset_d(encoding) && self.stop.lock().is_some()
                {
                    let value = rows.values[at];
                    drop(rows);
                    self.stop_at(
                        id,
                        state,
                        name,
                        encoding,
                        false,
                        Some(value),
                        "a read of a row that nothing wrote, whose reset value is marked D",
                    );
                    rows = self.rows[id].lock();
                }
                if rows.pmu.is_some() && pmu::REGISTERS.contains(&encoding) {
                    if state.retired == UNCOUNTED {
                        return rows.standing(encoding).filter(|_| write.is_none());
                    }
                    return Some(self.pmu_register(id, rows, state.retired, encoding, write));
                }
                if let Some(mut value) = write {
                    // The fault bits of `L2C_ERR_STS` clear on a write of 1
                    // while its bit 56 is set (card Z22, W1).
                    if encoding == L2C_ERR_STS && self.model == Model::AppleM1 {
                        let old = rows.values[at];
                        if old & L2C_ERR_STS_W1C != 0 {
                            value = value & !L2C_ERR_STS_FAULTS | old & L2C_ERR_STS_FAULTS & !value;
                        }
                    }
                    rows.values[at] = value;
                }
                let value = rows.values[at];
                drop(rows);
                if write.is_some() && encoding == VM_TMR_FIQ_ENA {
                    self.apply_fiq_mask(id);
                }
                // The L2 error registers are the cluster's (W1).
                if write.is_some()
                    && self.model == Model::AppleM1
                    && matches!(encoding, L2C_ERR_STS | L2C_ERR_ADR | L2C_ERR_INF)
                {
                    for other in self.cluster_cores(id).filter(|other| *other != id) {
                        self.set_value(other, encoding, value);
                    }
                }
                Some(value)
            }
        }
    }
}

impl Cores {
    /// An access of core `id` to a PMU register under `apple-m1` (card Z6),
    /// at the instruction count `now`: the counters count up to it first.
    fn pmu_register(
        &self,
        id: usize,
        mut rows: parking_lot::MutexGuard<'_, CoreRows>,
        now: u64,
        encoding: u16,
        write: Option<u64>,
    ) -> u64 {
        rows.pmu_advance(now);
        let slots = rows.pmu.expect("the PMU of apple-m1");
        let before = rows.pmu_deadline;
        let at = slots.0[pmu::REGISTERS
            .iter()
            .position(|e| *e == encoding)
            .expect("a PMU register")];
        if let Some(value) = write {
            rows.values[at] = if pmu::PMC.contains(&encoding) {
                value & pmu::COUNTER_MASK
            } else {
                value
            };
        }
        let fiq = rows.pmu_advance(now).unwrap_or(false);
        let after = rows.pmu_deadline;
        let value = if encoding == pmu::PMSR {
            pmu::Registers {
                values: &mut rows.values,
                slots,
            }
            .status()
        } else {
            rows.values[at]
        };
        drop(rows);
        self.fiq[id].set(FIQ_PMU, fiq);
        // A write that brings the next overflow nearer ends the slice, so
        // that the next one ends at it.
        if write.is_some()
            && after.is_some()
            && after != before
            && let Some(leave) = self.leave[id].lock().as_ref()
        {
            leave();
        }
        value
    }
}

/// The PMU of core `id` as what follows the instructions of its vCPU
/// (card Z6).
pub struct PmuWatch {
    pub cores: Arc<Cores>,
    pub id: usize,
}

impl crate::vcpu::emulated::InstructionWatch for PmuWatch {
    fn deadline(&self) -> Option<u64> {
        // The slice starts: the core runs.
        self.cores.down[self.id].store(false, Ordering::SeqCst);
        self.cores.pmu_deadline(self.id)
    }

    fn ran(&self, instructions: u64) {
        self.cores.pmu_ran(self.id, instructions);
    }
}

/// The state of the cores in a snapshot (card Z5): the value of each Apple
/// register of each core by its encoding, the fast IPI pending at each
/// core, `IPI_CR_EL1`, and the count at which each deferred request
/// arrives, on the machine's counter, which a restore puts back first. The
/// timers drive their FIQ sources again when the vCPUs take their state.
#[derive(serde::Serialize, serde::Deserialize)]
struct SavedCores {
    model: String,
    rows: Vec<Vec<(u16, u64)>>,
    pending: Vec<bool>,
    ipi_cr: u64,
    deferred: Vec<Option<u64>>,
}

impl Model {
    fn name(self) -> &'static str {
        match self {
            Self::Bringup => "vmlab-v8.0",
            Self::AppleM1 => "apple-m1",
        }
    }
}

impl Cores {
    /// The state of the cores, as the bytes of a snapshot section.
    pub fn save(&self) -> Result<Vec<u8>, String> {
        let saved = SavedCores {
            model: self.model.name().into(),
            rows: self
                .rows
                .iter()
                .map(|rows| {
                    let rows = rows.lock();
                    rows.rows
                        .iter()
                        .zip(&rows.values)
                        .map(|(row, value)| (row.0, *value))
                        .collect()
                })
                .collect(),
            pending: self
                .fiq
                .iter()
                .map(|fiq| fiq.sources() & FIQ_FAST_IPI != 0)
                .collect(),
            ipi_cr: *self.ipi_cr.lock(),
            deferred: self.deferred.lock().clone(),
        };
        serde_json::to_vec(&saved).map_err(|e| format!("apple/cores: {e}"))
    }

    /// Put the cores into the state of `bytes`. Nothing changes when they
    /// are of another model, count or register set.
    pub fn restore(&self, bytes: &[u8]) -> Result<(), String> {
        let saved: SavedCores =
            serde_json::from_slice(bytes).map_err(|e| format!("apple/cores: {e}"))?;
        if saved.model != self.model.name() {
            return Err(format!(
                "apple/cores: the snapshot is of the CPU model {}, and this machine has {}",
                saved.model,
                self.model.name()
            ));
        }
        let cpus = self.cpus();
        if saved.rows.len() != cpus || saved.pending.len() != cpus || saved.deferred.len() != cpus {
            return Err("apple/cores: the snapshot has another count of cores".into());
        }
        for (rows, saved) in self.rows.iter().zip(&saved.rows) {
            let rows = rows.lock();
            if rows.rows.len() != saved.len()
                || rows
                    .rows
                    .iter()
                    .zip(saved)
                    .any(|(row, (at, _))| row.0 != *at)
            {
                return Err("apple/cores: the snapshot has other Apple registers".into());
            }
        }
        for (id, (rows, values)) in self.rows.iter().zip(saved.rows).enumerate() {
            {
                let mut rows = rows.lock();
                for (slot, (_, value)) in rows.values.iter_mut().zip(values) {
                    *slot = value;
                }
            }
            self.fiq[id].set(FIQ_FAST_IPI, saved.pending[id]);
            // The counters hold their values, and count again from the
            // count at which the core is next seen (card Z6).
            let fiq = {
                let mut rows = rows.lock();
                rows.pmu_base = None;
                rows.pmu_deadline = None;
                let rows = &mut *rows;
                rows.pmu.is_some_and(|slots| {
                    pmu::Registers {
                        values: &mut rows.values,
                        slots,
                    }
                    .fiq()
                })
            };
            self.fiq[id].set(FIQ_PMU, fiq);
            self.apply_fiq_mask(id);
        }
        *self.ipi_cr.lock() = saved.ipi_cr;
        *self.deferred.lock() = saved.deferred;
        Ok(())
    }
}

/// The cores as a device of the snapshot registry.
pub struct CoresSnapshot(pub Arc<Cores>);

impl vmlab_hv_devices::Snapshot for CoresSnapshot {
    fn state_id(&self) -> String {
        "apple/cores".into()
    }

    fn save_state(&self) -> Result<Vec<u8>, vmlab_hv_devices::DeviceError> {
        self.0.save().map_err(vmlab_hv_devices::DeviceError::State)
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), vmlab_hv_devices::DeviceError> {
        self.0
            .restore(state)
            .map_err(vmlab_hv_devices::DeviceError::State)
    }
}

fn ipi_name(encoding: u16) -> &'static str {
    if encoding == IPI_RR_GLOBAL {
        "IPI_RR_GLOBAL_EL1"
    } else {
        "IPI_RR_LOCAL_EL1"
    }
}

#[cfg(test)]
mod tests;
