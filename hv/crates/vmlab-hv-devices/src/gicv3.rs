//! The Arm GICv3 interrupt controller as a device model in the process
//! (phase-aarch64-v8x DESIGN.md V2 to V5): the distributor, one
//! redistributor per CPU with its LPIs, and the CPU interface of each CPU,
//! whose registers are system registers that the machine adds to the core
//! (V3). The ITS that makes LPIs pending is `gicv3_its.rs` (V7).
//!
//! Sources: the Arm Generic Interrupt Controller Architecture Specification,
//! GIC architecture version 3 and version 4 (Arm IHI 0069), chapters 2 to 4,
//! 9 and 12, and what a running QEMU 11.1.3 answers with
//! `-machine virt,gic-version=3,its=off`
//! (`docs/hwref/virt-gicv3-oracle.json`, recorded by
//! `scripts/virt-devices-oracle.py --gicv3`). No QEMU source was read. Where
//! the specification leaves a choice, this model does what QEMU does:
//!
//! - One security state: `GICD_CTLR.DS` and `ARE` read 1 and the two group
//!   enables are the only bits that a write changes. `IGRPMODR` and `NSACR`
//!   read 0 and ignore a write. Group 0 goes to the FIQ line, group 1 to
//!   the IRQ line.
//! - Affinity routing is always on: the distributor's registers of the
//!   private interrupts (word 0 of the bit registers, the first 32 priority
//!   bytes, `ITARGETSR`, `GICD_SGIR`) read 0 and ignore a write. The
//!   private interrupts are in the SGI frame of each redistributor.
//! - The distributor says LPIs (`GICD_TYPER.LPIS`) and each redistributor
//!   physical LPIs (`GICR_TYPER.PLPIS`), and `GICR_CTLR.EnableLPIs`,
//!   `GICR_PROPBASER` and `GICR_PENDBASER` keep what a write gives them.
//!   Only an ITS makes an LPI pending (`set_lpi`), and only on a controller
//!   that has the guest memory of its tables (`attach_memory`): without it,
//!   QEMU's `its=off`, no LPI is ever pending. `GICD_TYPER.MBIS` is 0, so
//!   `GICD_SETSPI_NSR` and `GICD_CLRSPI_NSR` ignore a write.
//! - LPIs (INTID 8192 to 65535) are of group 1. Their configuration byte is
//!   read from the table of `GICR_PROPBASER` each time the candidate of the
//!   CPU is chosen, so an invalidation (`INV`, `INVALL`) only asks for that
//!   choice again. The pending LPIs of a redistributor are kept in the
//!   model: its pending table is read once, when `EnableLPIs` turns on
//!   without `GICR_PENDBASER.PTZ`, and written back when it turns off. An
//!   LPI has no active state: an acknowledge takes its pending state, and
//!   the end of interrupt drops the running priority only.
//! - `GICD_IROUTER` keeps all 64 bits that a write gives it.
//! - A redistributor wakes at a write of 0 to `GICR_WAKER.ProcessorSleep`,
//!   and `ChildrenAsleep` follows that bit at once.
//! - The SGIs reset disabled and edge-triggered. The configuration of a PPI
//!   can be written.
//! - A byte access reaches the priority registers only: elsewhere a byte
//!   read gives 0 and a byte write does nothing.
//! - An SPI goes to the CPU whose affinity its `GICD_IROUTER` names. The
//!   routing mode 1 of N is not built: the affinity decides there too.
//! - The CPU interface has 5 bits of priority and 5 of preemption: the
//!   priority mask keeps the top 5 bits, the binary points start at 2 and
//!   3, and the active priorities are `ICC_AP0R0_EL1` and `ICC_AP1R0_EL1`
//!   (the others are undefined). `ICC_CTLR_EL1` says 24-bit INTIDs, and a
//!   write changes `CBPR` and `EOImode` only.
//! - Group 1 is the Non-secure group 1 of a CPU without EL3: its group
//!   priority keeps the bits above `ICC_BPR1_EL1 - 1`, and with `CBPR` it
//!   takes that of group 0, `ICC_BPR1_EL1` reads `ICC_BPR0_EL1 + 1` (at
//!   most 7) and ignores a write. A binary point takes its least value for
//!   a smaller write, and then the low three bits of what it holds.
//! - An interrupt of priority 0xff is never the candidate. Of two of the
//!   same priority the one with the lower INTID is. `ICC_HPPIR0_EL1` and
//!   `ICC_HPPIR1_EL1` read 1023 while the group of the candidate is
//!   disabled in the CPU interface. An interrupt preempts when its group
//!   priority is below the running priority under the same mask.
//! - A write of `ICC_EOIR0_EL1` or `ICC_EOIR1_EL1` drops the priority only
//!   when the highest active priority is of that group (group 0 where both
//!   are), and then deactivates the interrupt it names unless `EOImode`.
//! - `ICC_SGI0R_EL1` and `ICC_ASGI1R_EL1` make an SGI pending only where
//!   it is of group 0, `ICC_SGI1R_EL1` only where it is of group 1. The
//!   range selector of the value is not used: bit `n` of the target list
//!   is the CPU of affinity level 0 `n` in the cluster that it names.
//!
//! What QEMU's CPU interface does was settled from its device source
//! (`hw/intc/arm_gicv3_cpuif.c`, which the rules of the repository allow
//! for a device), from the boot lockstep and from the lockstep of the CPU
//! interface (`examples/a64_gicv3_lockstep.rs` of `vmlab-hv-vmm`, DESIGN.md
//! V11). This file is written from the specification and those findings.
//!   `ICC_SRE_EL1` reads 7 and ignores a write.
//!
//! The model keeps one lock for the whole controller, as the GICv2 does:
//! the split of DESIGN.md V4 is not built. The ITS takes it after its own
//! lock, and nothing that holds it takes the lock of the ITS: the order is
//! `lock_order.rs`, which a debug build checks on each lock taken through
//! [`Gicv3::lock`].

use std::collections::BTreeSet;
use std::sync::Arc;

use parking_lot::{Mutex, MutexGuard};
use serde::{Deserialize, Serialize};
use vm_memory::{Bytes, GuestAddress};

pub use crate::gic::CpuLines;
use crate::lock_order::{Ordered, Rank};
use crate::{BusDevice, DeviceError, GuestMemory, IrqLine, Resettable, Snapshot};

/// The size of the distributor block.
pub const DISTRIBUTOR_SIZE: u64 = 0x1_0000;
/// The two 64 KiB frames of one redistributor: its control frame, then the
/// frame of its SGIs and PPIs.
pub const REDISTRIBUTOR_STRIDE: u64 = 0x2_0000;
const SGI_FRAME: u64 = 0x1_0000;
/// The CPUs that the one redistributor region of `virt` has room for:
/// 0xf6_0000 bytes from 0x080a_0000.
pub const MAX_CPUS: usize = 123;
/// The interrupt IDs below this are private to a CPU.
pub const PRIVATE: usize = 32;
const SGIS: usize = 16;
const SPURIOUS: u16 = 1023;
/// The first LPI.
pub const LPI_BASE: u32 = 8192;
/// The interrupt ID bits of the distributor (`GICD_TYPER.IDbits` + 1) and of
/// the ITS: the LPIs end below this.
pub const ID_BITS: u32 = 16;
/// The address bits of `GICR_PROPBASER` (51:12) and `GICR_PENDBASER` (51:16).
const PROPBASER_ADDRESS: u64 = 0x000f_ffff_ffff_f000;
const PENDBASER_ADDRESS: u64 = 0x000f_ffff_ffff_0000;
/// `GICR_PENDBASER.PTZ`: the pending table is zero. It reads back as
/// written, as QEMU's does.
const PENDBASER_PTZ: u64 = 1 << 62;
/// The bytes of a pending table that cover the INTIDs below the LPIs.
const PENDING_SKIP: u64 = (LPI_BASE / 8) as u64;
/// No priority is running: what `ICC_RPR_EL1` reads.
const IDLE: u16 = 0xff;
/// The priority bits that the CPU interface implements.
const PRIORITY_MASK: u8 = 0xf8;
/// The least binary points of group 0 and group 1.
const MIN_BPR0: u8 = 2;
const MIN_BPR1: u8 = 3;

const SNAPSHOT_MAGIC: &[u8; 5] = b"GIC3\x01";

/// `GICD_CTLR`: ARE and DS read 1.
const GICD_CTLR_FIXED: u32 = 1 << 4 | 1 << 6;
/// `GICD_TYPER` without the line count: IDbits 15, LPIS, no MBIS.
const GICD_TYPER: u32 = 0x037a_0000;
const IIDR: u32 = 0x43b;
/// `GICR_CTLR.CES`.
const GICR_CTLR_CES: u32 = 1 << 1;
/// `ICC_CTLR_EL1`: PRIbits 4 (five bits), IDbits 1 (24-bit INTIDs, as
/// QEMU's CPU interface reads, found by the boot lockstep) and A3V. The
/// bits that a write changes: CBPR, EOImode and PMHE.
const ICC_CTLR_FIXED: u64 = 4 << 8 | 1 << 11 | 1 << 15;
const ICC_CTLR_CBPR: u64 = 1 << 0;
const ICC_CTLR_EOIMODE: u64 = 1 << 1;
const ICC_CTLR_MASK: u64 = 0x3;
/// `ICC_SRE_EL1`: SRE, DFB and DIB.
const ICC_SRE: u64 = 7;

/// GICD_PIDR4 to 7, PIDR0 to 3 and CIDR0 to 3, from 0xffd0.
const DISTRIBUTOR_IDS: [u8; 12] = [0x44, 0, 0, 0, 0x92, 0xb4, 0x3b, 0, 0x0d, 0xf0, 0x05, 0xb1];
/// The same of a redistributor, in its control frame.
const REDISTRIBUTOR_IDS: [u8; 12] = [0x44, 0, 0, 0, 0x93, 0xb4, 0x3b, 0, 0x0d, 0xf0, 0x05, 0xb1];

/// The system registers of the CPU interface, as `op0:op1:CRn:CRm:op2`
/// encodings (Arm IHI 0069, chapter 12).
pub mod icc {
    pub const PMR: u16 = 0xc230;
    pub const IAR0: u16 = 0xc640;
    pub const EOIR0: u16 = 0xc641;
    pub const HPPIR0: u16 = 0xc642;
    pub const BPR0: u16 = 0xc643;
    pub const AP0R0: u16 = 0xc644;
    pub const AP0R3: u16 = 0xc647;
    pub const AP1R0: u16 = 0xc648;
    pub const AP1R3: u16 = 0xc64b;
    pub const DIR: u16 = 0xc659;
    pub const RPR: u16 = 0xc65b;
    pub const SGI1R: u16 = 0xc65d;
    pub const ASGI1R: u16 = 0xc65e;
    pub const SGI0R: u16 = 0xc65f;
    pub const IAR1: u16 = 0xc660;
    pub const EOIR1: u16 = 0xc661;
    pub const HPPIR1: u16 = 0xc662;
    pub const BPR1: u16 = 0xc663;
    pub const CTLR: u16 = 0xc664;
    pub const SRE: u16 = 0xc665;
    pub const IGRPEN0: u16 = 0xc666;
    pub const IGRPEN1: u16 = 0xc667;
}

/// The affinity of CPU `cpu`, as its `MPIDR_EL1` and the `reg` of its node
/// in the device tree give it: 16 CPUs to a cluster at affinity level 1, as
/// QEMU's `virt` with a GICv3 numbers them (DESIGN.md V5).
pub fn affinity(cpu: usize) -> u64 {
    ((cpu / 16) as u64) << 8 | (cpu % 16) as u64
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Irq {
    enabled: bool,
    /// Pending by an edge or by a write of `ISPENDR`.
    latch: bool,
    /// The level of the input.
    line: bool,
    active: bool,
    group1: bool,
    edge: bool,
    priority: u8,
    /// `GICD_IROUTER` of an SPI.
    route: u64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cpu {
    private: [Irq; PRIVATE],
    /// `GICR_CTLR.EnableLPIs`.
    enable_lpis: bool,
    /// `GICR_WAKER.ProcessorSleep`.
    asleep: bool,
    propbaser: u64,
    pendbaser: u64,
    // The CPU interface.
    pmr: u8,
    bpr0: u8,
    bpr1: u8,
    ctlr: u64,
    /// `ICC_IGRPEN0_EL1` and `ICC_IGRPEN1_EL1`.
    igrpen: [bool; 2],
    /// `ICC_AP0R0_EL1` and `ICC_AP1R0_EL1`: one bit per group priority.
    apr: [u32; 2],
    /// The candidate interrupt, kept by `update_cpu`.
    candidate: u16,
    /// The pending LPIs of the redistributor.
    #[serde(default)]
    lpis: BTreeSet<u16>,
    /// `GICR_PENDBASER.PTZ` as the last write gave it.
    #[serde(default)]
    ptz: bool,
    /// The priority of the candidate where it is an LPI.
    #[serde(skip)]
    lpi_priority: u8,
}

impl Cpu {
    fn reset() -> Self {
        let mut private = [Irq::default(); PRIVATE];
        for sgi in &mut private[..SGIS] {
            sgi.edge = true;
        }
        Self {
            private,
            enable_lpis: false,
            asleep: true,
            propbaser: 0,
            pendbaser: 0,
            pmr: 0,
            bpr0: MIN_BPR0,
            bpr1: MIN_BPR1,
            ctlr: 0,
            igrpen: [false; 2],
            apr: [0; 2],
            candidate: SPURIOUS,
            lpis: BTreeSet::new(),
            ptz: false,
            lpi_priority: 0,
        }
    }

    /// The priority that runs: the highest active priority, or `IDLE`.
    fn running(&self) -> u16 {
        match self.apr[0] | self.apr[1] {
            0 => IDLE,
            bits => (bits.trailing_zeros() as u16) << 3,
        }
    }

    /// The group with the highest active priority: group 0 where both have
    /// it, `None` where nothing is active.
    fn active_group(&self) -> Option<usize> {
        let [group0, group1] = self.apr.map(u32::trailing_zeros);
        if group1 < group0 {
            Some(1)
        } else if group0 < 32 {
            Some(0)
        } else {
            None
        }
    }

    /// The mask of the group priority of an interrupt of `group1`.
    fn group_mask(&self, group1: bool) -> u16 {
        let mask = if group1 && self.ctlr & ICC_CTLR_CBPR == 0 {
            0xffu16 << self.bpr1
        } else {
            0xffu16 << (self.bpr0 + 1)
        };
        mask & 0xff
    }

    /// What `ICC_BPR1_EL1` reads.
    fn bpr1_read(&self) -> u8 {
        if self.ctlr & ICC_CTLR_CBPR != 0 {
            (self.bpr0 + 1).min(7)
        } else {
            self.bpr1
        }
    }
}

/// The binary point that a write of `value` leaves, with its least value.
fn binary_point(value: u64, least: u8) -> u8 {
    (value.max(u64::from(least)) & 7) as u8
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    /// The two group enables of `GICD_CTLR`.
    ctlr: u32,
    cpus: Vec<Cpu>,
    spis: Vec<Irq>,
}

/// The distributor, the redistributors and the CPU interfaces of one GICv3.
pub struct Gicv3 {
    id: String,
    state: State,
    lines: Vec<CpuLines>,
    levels: Vec<[Option<bool>; 2]>,
    /// The guest memory of the LPI tables: `None` on a machine without an
    /// ITS.
    memory: Option<GuestMemory>,
}

impl Gicv3 {
    /// A controller for the CPUs of `lines` with `spis` shared interrupts.
    /// `spis` is a multiple of 32, and no more than 988.
    pub fn new(id: impl Into<String>, lines: Vec<CpuLines>, spis: usize) -> Arc<Mutex<Self>> {
        assert!(
            (1..=MAX_CPUS).contains(&lines.len()),
            "a GICv3 of virt has 1 to {MAX_CPUS} CPUs"
        );
        assert!(
            spis.is_multiple_of(32) && spis <= 988,
            "the SPIs come in words of 32, up to INTID 1019"
        );
        let cpus = lines.len();
        let mut gic = Self {
            id: id.into(),
            state: State {
                ctlr: 0,
                cpus: vec![Cpu::reset(); cpus],
                spis: vec![Irq::default(); spis],
            },
            levels: vec![[None; 2]; cpus],
            lines,
            memory: None,
        };
        gic.update();
        Arc::new(Mutex::new(gic))
    }

    /// Take the lock of the controller, in the order of `lock_order.rs`:
    /// after the lock of the ITS, never before it.
    pub fn lock(gic: &Mutex<Self>) -> Ordered<MutexGuard<'_, Self>> {
        Ordered::take(Rank::Controller, || gic.lock())
    }

    /// The CPUs of the controller.
    pub fn cpus(&self) -> usize {
        self.state.cpus.len()
    }

    /// Give the controller the guest memory that its LPI tables are in: the
    /// machine has an ITS.
    pub fn attach_memory(&mut self, memory: GuestMemory) {
        self.memory = Some(memory);
    }

    /// The configuration byte of the LPI `intid` of `cpu`, from its table:
    /// `None` where the table does not reach it or there is no memory.
    fn lpi_config(&self, cpu: usize, intid: u16) -> Option<u8> {
        let memory = self.memory.as_ref()?;
        let propbaser = self.state.cpus[cpu].propbaser;
        let bits = ((propbaser & 0x1f) as u32 + 1).min(ID_BITS);
        if u32::from(intid) >= 1 << bits {
            return None;
        }
        let at = (propbaser & PROPBASER_ADDRESS) + u64::from(u32::from(intid) - LPI_BASE);
        memory.read_obj::<u8>(GuestAddress(at)).ok()
    }

    /// Make the LPI `intid` pending in the redistributor of `cpu`, or take
    /// its pending state: the ITS (`INT`, `CLEAR`, a translated message).
    pub fn set_lpi(&mut self, cpu: usize, intid: u32, pending: bool) {
        if cpu >= self.cpus() || !(LPI_BASE..1 << ID_BITS).contains(&intid) {
            return;
        }
        let lpis = &mut self.state.cpus[cpu].lpis;
        let changed = if pending {
            lpis.insert(intid as u16)
        } else {
            lpis.remove(&(intid as u16))
        };
        if changed {
            self.update_cpu(cpu);
        }
    }

    /// Move the pending state of the LPI `intid` from the redistributor of
    /// `from` to that of `to` (`MOVI`).
    pub fn move_lpi(&mut self, from: usize, to: usize, intid: u32) {
        if from >= self.cpus() || to >= self.cpus() || from == to || intid >= 1 << ID_BITS {
            return;
        }
        if self.state.cpus[from].lpis.remove(&(intid as u16)) {
            self.update_cpu(from);
            self.set_lpi(to, intid, true);
        }
    }

    /// Move every pending LPI of `from` to `to` (`MOVALL`).
    pub fn move_all_lpis(&mut self, from: usize, to: usize) {
        if from >= self.cpus() || to >= self.cpus() || from == to {
            return;
        }
        let moved = std::mem::take(&mut self.state.cpus[from].lpis);
        if moved.is_empty() {
            return;
        }
        self.state.cpus[to].lpis.extend(moved);
        self.update_cpu(from);
        self.update_cpu(to);
    }

    /// Choose the candidate of `cpu` again after its LPI configuration may
    /// have changed (`INV`, `INVALL`).
    pub fn invalidate(&mut self, cpu: usize) {
        if cpu < self.cpus() {
            self.update_cpu(cpu);
        }
    }

    /// Whether the LPI `intid` is pending in the redistributor of `cpu`.
    pub fn lpi_pending(&self, cpu: usize, intid: u32) -> bool {
        intid < 1 << ID_BITS
            && self
                .state
                .cpus
                .get(cpu)
                .is_some_and(|state| state.lpis.contains(&(intid as u16)))
    }

    /// The pending table of `cpu` as far as its LPI ID bits reach: the
    /// address of its first LPI byte and how many bytes.
    fn pending_table(&self, cpu: usize) -> (u64, u64) {
        let state = &self.state.cpus[cpu];
        let bits = ((state.propbaser & 0x1f) as u32 + 1).min(ID_BITS);
        let bytes = (1u64 << bits) / 8;
        (
            (state.pendbaser & PENDBASER_ADDRESS) + PENDING_SKIP,
            bytes.saturating_sub(PENDING_SKIP),
        )
    }

    /// `GICR_CTLR.EnableLPIs` turns on: read the pending table unless the
    /// guest said it is zero.
    fn load_pending(&mut self, cpu: usize) {
        let Some(memory) = &self.memory else { return };
        if self.state.cpus[cpu].ptz {
            return;
        }
        let (at, bytes) = self.pending_table(cpu);
        let mut table = vec![0u8; bytes as usize];
        if memory.read_slice(&mut table, GuestAddress(at)).is_err() {
            return;
        }
        let lpis = &mut self.state.cpus[cpu].lpis;
        for (index, byte) in table.iter().enumerate() {
            for bit in 0..8 {
                if byte & (1 << bit) != 0 {
                    lpis.insert((LPI_BASE as usize + index * 8 + bit) as u16);
                }
            }
        }
    }

    /// `GICR_CTLR.EnableLPIs` turns off: write the pending LPIs to the
    /// table, and the redistributor keeps none.
    fn store_pending(&mut self, cpu: usize) {
        let lpis = std::mem::take(&mut self.state.cpus[cpu].lpis);
        let Some(memory) = &self.memory else { return };
        let (at, bytes) = self.pending_table(cpu);
        let mut table = vec![0u8; bytes as usize];
        for lpi in lpis {
            let index = (u32::from(lpi) - LPI_BASE) as usize;
            if let Some(byte) = table.get_mut(index / 8) {
                *byte |= 1 << (index % 8);
            }
        }
        let _ = memory.write_slice(&table, GuestAddress(at));
    }

    fn interrupts(&self) -> usize {
        PRIVATE + self.state.spis.len()
    }

    fn irq(&self, cpu: usize, n: usize) -> &Irq {
        if n < PRIVATE {
            &self.state.cpus[cpu].private[n]
        } else {
            &self.state.spis[n - PRIVATE]
        }
    }

    fn irq_mut(&mut self, cpu: usize, n: usize) -> &mut Irq {
        if n < PRIVATE {
            &mut self.state.cpus[cpu].private[n]
        } else {
            &mut self.state.spis[n - PRIVATE]
        }
    }

    fn pending(irq: &Irq) -> bool {
        irq.latch || (!irq.edge && irq.line)
    }

    /// The CPU whose affinity the route of an SPI names, if any.
    fn target(&self, route: u64) -> Option<usize> {
        let wanted = (route & 0xff_ffff) | ((route >> 32) & 0xff) << 24;
        let cpu = ((wanted >> 8) as usize) * 16 + (wanted & 0xff) as usize;
        (wanted & !0xffff == 0 && wanted & 0xf0 == 0 && cpu < self.cpus()).then_some(cpu)
    }

    fn routed(&self, cpu: usize, n: usize) -> bool {
        n < PRIVATE || self.target(self.state.spis[n - PRIVATE].route) == Some(cpu)
    }

    /// Whether the candidate `irq` of `cpu` can preempt: its group is
    /// enabled in the CPU interface, its priority is under the mask, and
    /// its group priority is above the running priority.
    fn signalled(&self, cpu: usize, irq: &Irq) -> bool {
        let state = &self.state.cpus[cpu];
        if !state.igrpen[usize::from(irq.group1)] || irq.priority >= state.pmr {
            return false;
        }
        let running = state.running();
        let mask = state.group_mask(irq.group1);
        running == IDLE || u16::from(irq.priority) & mask < running & mask
    }

    /// Find the candidate of `cpu` again and drive its lines.
    fn update_cpu(&mut self, cpu: usize) {
        let mut best = (0xffu16, SPURIOUS);
        if self.state.ctlr & 3 != 0 {
            for n in 0..self.interrupts() {
                let irq = self.irq(cpu, n);
                if irq.enabled
                    && !irq.active
                    && u16::from(irq.priority) < best.0
                    && self.state.ctlr & (1 << u32::from(irq.group1)) != 0
                    && Self::pending(irq)
                    && self.routed(cpu, n)
                {
                    best = (u16::from(irq.priority), n as u16);
                }
            }
            // LPIs are of group 1, and the lowest INTID wins a tie, so an
            // LPI wins only by a lower priority.
            if self.state.ctlr & 2 != 0 && self.state.cpus[cpu].enable_lpis {
                for &lpi in &self.state.cpus[cpu].lpis {
                    let Some(config) = self.lpi_config(cpu, lpi) else {
                        continue;
                    };
                    let priority = u16::from(config & 0xfc);
                    if config & 1 != 0 && priority < best.0 {
                        best = (priority, lpi);
                    }
                }
            }
        }
        let candidate = best.1;
        let state = &mut self.state.cpus[cpu];
        state.candidate = candidate;
        if u32::from(candidate) >= LPI_BASE {
            state.lpi_priority = best.0 as u8;
        }
        let (mut irq_level, mut fiq_level) = (false, false);
        if let Some(irq) = self.candidate_irq(cpu)
            && self.signalled(cpu, &irq)
        {
            if irq.group1 {
                irq_level = true;
            } else {
                fiq_level = true;
            }
        }
        let lines = &self.lines[cpu];
        for (slot, (line, level)) in [(&lines.irq, irq_level), (&lines.fiq, fiq_level)]
            .into_iter()
            .enumerate()
        {
            if self.levels[cpu][slot] != Some(level) {
                self.levels[cpu][slot] = Some(level);
                line.set_level(level);
            }
        }
    }

    fn update(&mut self) {
        for cpu in 0..self.cpus() {
            self.update_cpu(cpu);
        }
    }

    /// The candidate of `cpu` as an interrupt: an LPI is an enabled edge of
    /// group 1 with the priority of its configuration.
    fn candidate_irq(&self, cpu: usize) -> Option<Irq> {
        let state = &self.state.cpus[cpu];
        match state.candidate {
            SPURIOUS => None,
            lpi if u32::from(lpi) >= LPI_BASE => Some(Irq {
                enabled: true,
                latch: true,
                group1: true,
                edge: true,
                priority: state.lpi_priority,
                ..Irq::default()
            }),
            n => Some(*self.irq(cpu, usize::from(n))),
        }
    }

    /// Update the CPUs that the interrupt `n` can reach.
    fn update_for(&mut self, cpu: usize, n: usize) {
        if n < PRIVATE {
            return self.update_cpu(cpu);
        }
        if let Some(target) = self.target(self.state.spis[n - PRIVATE].route) {
            self.update_cpu(target);
        }
    }

    fn set_line(&mut self, cpu: usize, n: usize, high: bool) {
        let irq = self.irq_mut(cpu, n);
        if high && !irq.line && irq.edge {
            irq.latch = true;
        }
        irq.line = high;
        self.update_for(cpu, n);
    }

    /// Drive the input of the shared interrupt `spi` (INTID `spi` + 32).
    pub fn set_spi(&mut self, spi: usize, high: bool) {
        if spi < self.state.spis.len() {
            self.set_line(0, PRIVATE + spi, high);
        }
    }

    /// Drive the input of the private interrupt `ppi` (INTID 16 to 31) of
    /// `cpu`.
    pub fn set_ppi(&mut self, cpu: usize, ppi: usize, high: bool) {
        if cpu < self.cpus() && (SGIS..PRIVATE).contains(&ppi) {
            self.set_line(cpu, ppi, high);
        }
    }

    /// The input of the shared interrupt `spi` as a line for a device.
    pub fn spi_line(gic: &Arc<Mutex<Self>>, spi: usize) -> Arc<dyn IrqLine> {
        Arc::new(Input {
            gic: gic.clone(),
            cpu: 0,
            interrupt: PRIVATE + spi,
        })
    }

    /// The input of the private interrupt `ppi` of `cpu` as a line.
    pub fn ppi_line(gic: &Arc<Mutex<Self>>, cpu: usize, ppi: usize) -> Arc<dyn IrqLine> {
        Arc::new(Input {
            gic: gic.clone(),
            cpu,
            interrupt: ppi,
        })
    }

    // ---- the CPU interface ---------------------------------------------

    /// An access of the CPU `cpu` at the exception level `el` to the system
    /// register `encoding`: `write` is the value of an `MSR`. `None`: the
    /// CPU interface has no such register for this access, and the CPU
    /// takes the Undefined Instruction exception. Else what an `MRS` reads.
    pub fn system_register(
        &mut self,
        cpu: usize,
        el: u8,
        encoding: u16,
        write: Option<u64>,
    ) -> Option<u64> {
        if el == 0 || cpu >= self.cpus() {
            return None;
        }
        match write {
            None => self.icc_read(cpu, encoding),
            Some(value) => self.icc_write(cpu, encoding, value).then_some(0),
        }
    }

    fn icc_read(&mut self, cpu: usize, encoding: u16) -> Option<u64> {
        let state = &self.state.cpus[cpu];
        Some(match encoding {
            icc::PMR => u64::from(state.pmr),
            icc::IAR0 => self.acknowledge(cpu, false),
            icc::IAR1 => self.acknowledge(cpu, true),
            icc::HPPIR0 => self.highest_pending(cpu, false),
            icc::HPPIR1 => self.highest_pending(cpu, true),
            icc::BPR0 => u64::from(state.bpr0),
            icc::BPR1 => u64::from(state.bpr1_read()),
            icc::AP0R0 => u64::from(state.apr[0]),
            icc::AP1R0 => u64::from(state.apr[1]),
            icc::RPR => u64::from(state.running()),
            icc::CTLR => state.ctlr | ICC_CTLR_FIXED,
            icc::SRE => ICC_SRE,
            icc::IGRPEN0 => u64::from(state.igrpen[0]),
            icc::IGRPEN1 => u64::from(state.igrpen[1]),
            _ => return None,
        })
    }

    fn icc_write(&mut self, cpu: usize, encoding: u16, value: u64) -> bool {
        let state = &mut self.state.cpus[cpu];
        match encoding {
            icc::PMR => state.pmr = value as u8 & PRIORITY_MASK,
            icc::BPR0 => state.bpr0 = binary_point(value, MIN_BPR0),
            icc::BPR1 if state.ctlr & ICC_CTLR_CBPR != 0 => {}
            icc::BPR1 => state.bpr1 = binary_point(value, MIN_BPR1),
            icc::AP0R0 => state.apr[0] = value as u32,
            icc::AP1R0 => state.apr[1] = value as u32,
            icc::CTLR => state.ctlr = value & ICC_CTLR_MASK,
            icc::SRE => {}
            icc::IGRPEN0 => state.igrpen[0] = value & 1 != 0,
            icc::IGRPEN1 => state.igrpen[1] = value & 1 != 0,
            icc::EOIR0 => self.end_of_interrupt(cpu, false, value),
            icc::EOIR1 => self.end_of_interrupt(cpu, true, value),
            icc::DIR => self.deactivate(cpu, value),
            // With one security state ASGI1R asks for group 0.
            icc::SGI0R | icc::ASGI1R => self.software_interrupt(cpu, false, value),
            icc::SGI1R => self.software_interrupt(cpu, true, value),
            _ => return false,
        }
        self.update_cpu(cpu);
        true
    }

    fn acknowledge(&mut self, cpu: usize, group1: bool) -> u64 {
        let candidate = self.state.cpus[cpu].candidate;
        let Some(irq) = self.candidate_irq(cpu) else {
            return u64::from(SPURIOUS);
        };
        if irq.group1 != group1 || !self.signalled(cpu, &irq) {
            return u64::from(SPURIOUS);
        }
        let state = &mut self.state.cpus[cpu];
        let level = (u16::from(irq.priority) & state.group_mask(irq.group1)) >> 3;
        state.apr[usize::from(group1)] |= 1 << level;
        if u32::from(candidate) >= LPI_BASE {
            state.lpis.remove(&candidate);
            self.update_cpu(cpu);
            return u64::from(candidate);
        }
        let n = usize::from(candidate);
        let irq = self.irq_mut(cpu, n);
        irq.latch = false;
        irq.active = true;
        self.update_for(cpu, n);
        self.update_cpu(cpu);
        u64::from(candidate)
    }

    fn highest_pending(&self, cpu: usize, group1: bool) -> u64 {
        let state = &self.state.cpus[cpu];
        let candidate = state.candidate;
        let Some(irq) = self.candidate_irq(cpu) else {
            return u64::from(SPURIOUS);
        };
        if !state.igrpen[usize::from(irq.group1)] || irq.group1 != group1 {
            return u64::from(SPURIOUS);
        }
        u64::from(candidate)
    }

    fn end_of_interrupt(&mut self, cpu: usize, group1: bool, value: u64) {
        let n = (value & 0xff_ffff) as usize;
        let lpi = (LPI_BASE as usize..1 << ID_BITS).contains(&n);
        if n >= self.interrupts() && !lpi {
            return;
        }
        let state = &mut self.state.cpus[cpu];
        let group = usize::from(group1);
        if state.active_group() != Some(group) {
            return;
        }
        state.apr[group] &= state.apr[group] - 1;
        // An LPI has no active state to take.
        if !lpi && state.ctlr & ICC_CTLR_EOIMODE == 0 {
            self.irq_mut(cpu, n).active = false;
            self.update_for(cpu, n);
        }
    }

    fn deactivate(&mut self, cpu: usize, value: u64) {
        let n = (value & 0xff_ffff) as usize;
        if n < self.interrupts() && self.state.cpus[cpu].ctlr & ICC_CTLR_EOIMODE != 0 {
            self.irq_mut(cpu, n).active = false;
            self.update_for(cpu, n);
        }
    }

    /// `ICC_SGI0R_EL1`, `ICC_SGI1R_EL1` and `ICC_ASGI1R_EL1`: the SGI goes
    /// pending in each CPU that the value names where it is of `group1`.
    fn software_interrupt(&mut self, from: usize, group1: bool, value: u64) {
        let id = ((value >> 24) & 0xf) as usize;
        let all_others = value & 1 << 40 != 0;
        let cluster =
            (value >> 16) & 0xff | ((value >> 32) & 0xff) << 8 | ((value >> 48) & 0xff) << 16;
        let list = value & 0xffff;
        for target in 0..self.cpus() {
            let affinity = affinity(target);
            let named = if all_others {
                target != from
            } else {
                cluster == affinity >> 8 && list & 1 << (affinity & 0xff) != 0
            };
            let sgi = &mut self.state.cpus[target].private[id];
            if named && sgi.group1 == group1 {
                sgi.latch = true;
                if target != from {
                    self.update_cpu(target);
                }
            }
        }
    }

    // ---- the distributor -----------------------------------------------

    /// One word of a register that has a bit per interrupt. Word 0 is
    /// private: the redistributor has it.
    fn bits(&self, cpu: usize, word: usize, bit: impl Fn(&Irq) -> bool) -> u32 {
        (0..32)
            .filter(|index| {
                let n = word * 32 + index;
                n < self.interrupts() && bit(self.irq(cpu, n))
            })
            .fold(0, |value, index| value | 1 << index)
    }

    /// Run `change` for each interrupt that `value` names in the word.
    fn each(&mut self, cpu: usize, word: usize, value: u32, change: impl Fn(&mut Irq)) {
        for index in 0..32 {
            let n = word * 32 + index;
            if value & (1 << index) != 0 && n < self.interrupts() {
                change(self.irq_mut(cpu, n));
            }
        }
    }

    /// A write of a bit register: the set and clear pairs from `base`.
    /// `false`: the offset is no such register.
    fn write_bits(&mut self, cpu: usize, offset: u64, word: usize, value: u32) -> bool {
        match offset {
            0x080..=0x0fc => {
                for index in 0..32 {
                    let n = word * 32 + index;
                    if n < self.interrupts() {
                        self.irq_mut(cpu, n).group1 = value & (1 << index) != 0;
                    }
                }
            }
            0x100..=0x17c => self.each(cpu, word, value, |irq| irq.enabled = true),
            0x180..=0x1fc => self.each(cpu, word, value, |irq| irq.enabled = false),
            0x200..=0x27c => self.each(cpu, word, value, |irq| irq.latch = true),
            0x280..=0x2fc => self.each(cpu, word, value, |irq| irq.latch = false),
            0x300..=0x37c => self.each(cpu, word, value, |irq| irq.active = true),
            0x380..=0x3fc => self.each(cpu, word, value, |irq| irq.active = false),
            _ => return false,
        }
        true
    }

    fn read_bits(&self, cpu: usize, offset: u64, word: usize) -> Option<u32> {
        Some(match offset {
            0x080..=0x0fc => self.bits(cpu, word, |irq| irq.group1),
            0x100..=0x1fc => self.bits(cpu, word, |irq| irq.enabled),
            0x200..=0x2fc => self.bits(cpu, word, Self::pending),
            0x300..=0x3fc => self.bits(cpu, word, |irq| irq.active),
            _ => return None,
        })
    }

    fn configuration(&self, cpu: usize, word: usize) -> u32 {
        (0..16)
            .filter(|index| {
                let n = word * 16 + index;
                n < self.interrupts() && self.irq(cpu, n).edge
            })
            .fold(0, |value, index| value | 2 << (index * 2))
    }

    fn set_configuration(&mut self, cpu: usize, word: usize, value: u32) {
        for index in 0..16 {
            let n = word * 16 + index;
            if (SGIS..self.interrupts()).contains(&n) {
                self.irq_mut(cpu, n).edge = value & (2 << (index * 2)) != 0;
            }
        }
    }

    fn priority(&self, cpu: usize, n: usize) -> u8 {
        if n < self.interrupts() {
            self.irq(cpu, n).priority
        } else {
            0
        }
    }

    fn distributor_read(&self, offset: u64) -> u32 {
        let word = ((offset & 0x7f) / 4) as usize;
        match offset {
            0x0000 => self.state.ctlr | GICD_CTLR_FIXED,
            0x0004 => GICD_TYPER | (self.interrupts() / 32 - 1) as u32,
            0x0008 => IIDR,
            // Word 0 of each bit register is private.
            0x080..=0x3fc if word == 0 => 0,
            0x080..=0x3fc => self.read_bits(0, offset, word).unwrap_or(0),
            0x0420..=0x07fc => u32::from_le_bytes(std::array::from_fn(|index| {
                self.priority(0, (offset - 0x400) as usize + index)
            })),
            0x0c08..=0x0cfc => self.configuration(0, ((offset - 0xc00) / 4) as usize),
            0x6100..=0x7fdc => {
                let n = ((offset - 0x6000) / 8) as usize;
                if n < self.interrupts() {
                    let route = self.state.spis[n - PRIVATE].route;
                    (route >> ((offset & 4) * 8)) as u32
                } else {
                    0
                }
            }
            0xffd0..=0xfffc => u32::from(DISTRIBUTOR_IDS[((offset - 0xffd0) / 4) as usize]),
            _ => 0,
        }
    }

    fn distributor_write(&mut self, offset: u64, value: u32) {
        let word = ((offset & 0x7f) / 4) as usize;
        match offset {
            0x0000 => {
                self.state.ctlr = value & 3;
                return self.update();
            }
            0x080..=0x3fc if word == 0 => return,
            0x080..=0x3fc => {
                self.write_bits(0, offset, word, value);
            }
            0x0420..=0x07fc => {
                for (index, byte) in value.to_le_bytes().into_iter().enumerate() {
                    self.write_priority(0, (offset - 0x400) as usize + index, byte);
                }
            }
            0x0c08..=0x0cfc => self.set_configuration(0, ((offset - 0xc00) / 4) as usize, value),
            0x6100..=0x7fdc => {
                let n = ((offset - 0x6000) / 8) as usize;
                if n < self.interrupts() {
                    let route = &mut self.state.spis[n - PRIVATE].route;
                    let shift = (offset & 4) * 8;
                    *route = (*route & !(0xffff_ffff << shift)) | u64::from(value) << shift;
                }
            }
            _ => return,
        }
        // A write of a distributor register can change any CPU's candidate.
        self.update();
    }

    fn write_priority(&mut self, cpu: usize, n: usize, value: u8) {
        if n < self.interrupts() {
            self.irq_mut(cpu, n).priority = value;
        }
    }

    // ---- the redistributors --------------------------------------------

    fn redistributor_read(&self, cpu: usize, offset: u64) -> u32 {
        let state = &self.state.cpus[cpu];
        match offset {
            0x0000 => GICR_CTLR_CES | u32::from(state.enable_lpis),
            0x0004 => IIDR,
            0x0008 => {
                let last = cpu + 1 == self.cpus();
                1 | u32::from(last) << 4 | (cpu as u32) << 8 | 1 << 24
            }
            0x000c => affinity(cpu) as u32,
            0x0014 => u32::from(state.asleep) * 6,
            0x0070 => state.propbaser as u32,
            0x0074 => (state.propbaser >> 32) as u32,
            0x0078 => state.pendbaser as u32,
            0x007c => (state.pendbaser >> 32) as u32,
            0xffd0..=0xfffc => u32::from(REDISTRIBUTOR_IDS[((offset - 0xffd0) / 4) as usize]),
            // The SGI and PPI frame.
            0x1_0080 | 0x1_0100 | 0x1_0180 | 0x1_0200 | 0x1_0280 | 0x1_0300 | 0x1_0380 => {
                self.read_bits(cpu, offset - SGI_FRAME, 0).unwrap_or(0)
            }
            0x1_0400..=0x1_041c => u32::from_le_bytes(std::array::from_fn(|index| {
                self.priority(cpu, (offset - SGI_FRAME - 0x400) as usize + index)
            })),
            0x1_0c00 => 0xaaaa_aaaa,
            0x1_0c04 => self.configuration(cpu, 1),
            _ => 0,
        }
    }

    fn redistributor_write(&mut self, cpu: usize, offset: u64, value: u32) {
        let state = &mut self.state.cpus[cpu];
        let low = |old: u64| (old & !0xffff_ffff) | u64::from(value);
        let high = |old: u64| (old & 0xffff_ffff) | u64::from(value) << 32;
        match offset {
            0x0000 => {
                let enable = value & 1 != 0;
                if enable != state.enable_lpis {
                    state.enable_lpis = enable;
                    if enable {
                        self.load_pending(cpu);
                    } else {
                        self.store_pending(cpu);
                    }
                    self.update_cpu(cpu);
                }
            }
            0x0014 => state.asleep = value & 2 != 0,
            0x0070 => state.propbaser = low(state.propbaser),
            0x0074 => state.propbaser = high(state.propbaser),
            0x0078 => state.pendbaser = low(state.pendbaser),
            0x007c => {
                state.pendbaser = high(state.pendbaser);
                state.ptz = state.pendbaser & PENDBASER_PTZ != 0;
            }
            0x1_0080 | 0x1_0100 | 0x1_0180 | 0x1_0200 | 0x1_0280 | 0x1_0300 | 0x1_0380 => {
                self.write_bits(cpu, offset - SGI_FRAME, 0, value);
                self.update_cpu(cpu);
            }
            0x1_0400..=0x1_041c => {
                for (index, byte) in value.to_le_bytes().into_iter().enumerate() {
                    self.write_priority(cpu, (offset - SGI_FRAME - 0x400) as usize + index, byte);
                }
                self.update_cpu(cpu);
            }
            0x1_0c04 => {
                self.set_configuration(cpu, 1, value);
                self.update_cpu(cpu);
            }
            _ => {}
        }
    }
}

/// The bytes of `data` as a register value, zero-extended.
fn value_of(data: &[u8]) -> u64 {
    let mut value = [0; 8];
    for (value, byte) in value.iter_mut().zip(data) {
        *value = *byte;
    }
    u64::from_le_bytes(value)
}

fn fill(data: &mut [u8], value: u64) {
    for (byte, value) in data.iter_mut().zip(value.to_le_bytes()) {
        *byte = value;
    }
}

struct Input {
    gic: Arc<Mutex<Gicv3>>,
    cpu: usize,
    interrupt: usize,
}

impl IrqLine for Input {
    fn set_level(&self, high: bool) {
        let mut gic = Gicv3::lock(&self.gic);
        if self.interrupt < PRIVATE {
            gic.set_ppi(self.cpu, self.interrupt, high);
        } else {
            gic.set_spi(self.interrupt - PRIVATE, high);
        }
    }
}

/// An access of 1, 2, 4 or 8 bytes as accesses of whole 32-bit registers:
/// `read` and `write` take the offset of a word. A byte access reaches the
/// priority bytes only (`bytes`).
fn access_read(offset: u64, data: &mut [u8], bytes: bool, read: impl Fn(u64) -> u32) {
    let value = match data.len() {
        8 if offset & 7 == 0 => u64::from(read(offset)) | u64::from(read(offset + 4)) << 32,
        4 if offset & 3 == 0 => u64::from(read(offset)),
        1 | 2 if bytes => u64::from(read(offset & !3)) >> ((offset & 3) * 8),
        _ => 0,
    };
    fill(data, value);
}

/// The distributor block of a [`Gicv3`] on the bus.
pub struct Distributor(pub Arc<Mutex<Gicv3>>);

fn priority_byte(offset: u64) -> bool {
    (0x400..0x800).contains(&offset)
}

impl BusDevice for Distributor {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let gic = Gicv3::lock(&self.0);
        access_read(offset, data, priority_byte(offset), |at| {
            gic.distributor_read(at)
        });
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        let mut gic = Gicv3::lock(&self.0);
        let value = value_of(data);
        match data.len() {
            8 if offset & 7 == 0 => {
                gic.distributor_write(offset, value as u32);
                gic.distributor_write(offset + 4, (value >> 32) as u32);
            }
            4 if offset & 3 == 0 => gic.distributor_write(offset, value as u32),
            1 | 2 if priority_byte(offset) => {
                for (index, byte) in data.iter().enumerate() {
                    gic.write_priority(0, (offset - 0x400) as usize + index, *byte);
                }
                gic.update();
            }
            _ => {}
        }
    }
}

/// The redistributors of a [`Gicv3`] on the bus: the frames of CPU `n` at
/// `n * REDISTRIBUTOR_STRIDE`.
pub struct Redistributors(pub Arc<Mutex<Gicv3>>);

impl Redistributors {
    /// The bytes that the redistributors of `cpus` CPUs take on the bus.
    pub fn size(cpus: usize) -> u64 {
        cpus as u64 * REDISTRIBUTOR_STRIDE
    }
}

fn redistributor_priority(within: u64) -> bool {
    (SGI_FRAME + 0x400..SGI_FRAME + 0x420).contains(&within)
}

impl BusDevice for Redistributors {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let gic = Gicv3::lock(&self.0);
        let cpu = (offset / REDISTRIBUTOR_STRIDE) as usize;
        let within = offset % REDISTRIBUTOR_STRIDE;
        if cpu >= gic.cpus() {
            return data.fill(0);
        }
        access_read(within, data, redistributor_priority(within), |at| {
            gic.redistributor_read(cpu, at)
        });
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        let mut gic = Gicv3::lock(&self.0);
        let cpu = (offset / REDISTRIBUTOR_STRIDE) as usize;
        let within = offset % REDISTRIBUTOR_STRIDE;
        if cpu >= gic.cpus() {
            return;
        }
        let value = value_of(data);
        match data.len() {
            8 if within & 7 == 0 => {
                gic.redistributor_write(cpu, within, value as u32);
                gic.redistributor_write(cpu, within + 4, (value >> 32) as u32);
            }
            4 if within & 3 == 0 => gic.redistributor_write(cpu, within, value as u32),
            1 | 2 if redistributor_priority(within) => {
                for (index, byte) in data.iter().enumerate() {
                    let n = (within - SGI_FRAME - 0x400) as usize + index;
                    gic.write_priority(cpu, n, *byte);
                }
                gic.update_cpu(cpu);
            }
            _ => {}
        }
    }
}

impl Resettable for Gicv3 {
    /// The inputs go low with the rest: each device drives its line again
    /// when it is reset.
    fn reset(&mut self) -> Result<(), DeviceError> {
        for cpu in &mut self.state.cpus {
            *cpu = Cpu::reset();
        }
        self.state.ctlr = 0;
        self.state.spis.fill(Irq::default());
        self.update();
        Ok(())
    }
}

impl Snapshot for Gicv3 {
    fn state_id(&self) -> String {
        self.id.clone()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        let mut bytes = SNAPSHOT_MAGIC.to_vec();
        bytes.extend(
            serde_json::to_vec(&self.state)
                .map_err(|error| DeviceError::State(error.to_string()))?,
        );
        Ok(bytes)
    }

    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceError> {
        let invalid = |what: &str| DeviceError::State(format!("{}: {what}", self.id));
        let Some(body) = bytes.strip_prefix(SNAPSHOT_MAGIC) else {
            return Err(invalid("invalid GICv3 state or version"));
        };
        let state: State =
            serde_json::from_slice(body).map_err(|error| invalid(&error.to_string()))?;
        if state.cpus.len() != self.state.cpus.len() || state.spis.len() != self.state.spis.len() {
            return Err(invalid("the state is of a GICv3 of another size"));
        }
        if state.cpus.iter().any(|cpu| {
            cpu.bpr0 > 7
                || cpu.bpr1 > 7
                || cpu.pmr & !PRIORITY_MASK != 0
                || cpu.ctlr & !ICC_CTLR_MASK != 0
        }) {
            return Err(invalid("a register of a CPU interface is out of range"));
        }
        if state
            .cpus
            .iter()
            .any(|cpu| cpu.lpis.iter().any(|lpi| u32::from(*lpi) < LPI_BASE))
        {
            return Err(invalid("a pending LPI is below the LPIs"));
        }
        self.state = state;
        self.levels.fill([None; 2]);
        self.update();
        Ok(())
    }
}

#[cfg(test)]
#[path = "gicv3_tests.rs"]
mod tests;
