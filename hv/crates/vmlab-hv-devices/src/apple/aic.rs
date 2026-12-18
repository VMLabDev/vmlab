//! The interrupt controller of the Apple M1 (phase asahi H4, card Z2): the
//! AIC, version 1 (`apple,t8103-aic` in the Linux tree), at
//! `0x2_3b10_0000` on the T8103. A second interrupt controller beside the
//! GICv2: it drives the IRQ line of each CPU and nothing else. The timers,
//! the fast IPI and the PMU of a core bypass it and drive its FIQ line
//! (H5, in the machine).
//!
//! Sources: W1, the Asahi page "Apple Interrupt Controller (AIC)": the
//! register map, the SET and CLR pairs, the IPI flow and the hardware IRQ
//! flow; W4, Linux's `irq-apple-aic.c` and the binding header
//! `apple-aic.h`: which registers the driver uses on a version 1 AIC, the
//! form of the event register, the per-CPU view of the IPIs at 0x5000, and
//! the node `interrupt-controller@23b100000` of `t8103.dtsi` for the
//! address; W2, m1n1 v1.9.9 (`src/aic.c`, `src/aic_regs.h`, `src/smp.c`).
//! Read for facts, nothing copied.
//!
//! What the model does:
//!
//! - 896 IRQs (`INFO` reads the count), each with a hardware level from its
//!   device, a software bit (`SW_SET`, `SW_CLR`) that is ORed with it, a
//!   mask bit (`MASK_SET`, `MASK_CLR`) and a target mask of CPUs
//!   (`TARGET_CPU`, one word per IRQ). `HW_STATE` reads the hardware
//!   levels. Each SET and CLR register reads the state that it changes.
//! - An IRQ is pending at a CPU when its level or its software bit is set,
//!   it is not masked, and its target mask names the CPU. The IRQ line of a
//!   CPU is high while an IRQ or an IPI is pending at it.
//! - A read of `EVENT` takes the first pending IRQ of the reading CPU, by
//!   number, and masks it: it reads `1 << 16 | irq`. With none, an unmasked
//!   pending IPI: the "other" IPI reads `4 << 16 | 1` and the "self" IPI
//!   `4 << 16 | 2`, and the read masks it. With nothing pending it reads 0.
//! - An edge on an IRQ ([`Aic::pulse_irq`], card Z21: the message
//!   interrupts of the PCIe ports, 704 to 735) is latched and pending like
//!   a high level until the read of `EVENT` that takes it.
//! - The IPIs, two per CPU: `IPI_SEND` sets the "other" IPI of each CPU of
//!   bits 0 to 7 and, with bit 31, the "self" IPI of the writer. `IPI_ACK`
//!   clears and `IPI_MASK_SET` and `IPI_MASK_CLR` mask and unmask the
//!   writer's IPIs, bit 0 for "other" and bit 31 for "self".
//! - The block at `0x2000` is the view of the CPU that accesses it ("who
//!   am I": `WHOAMI` reads its number). The block of 128 bytes at `0x5000 +
//!   cpu * 0x80` is the same view of CPU `cpu`, from any CPU; there, the
//!   word at 0x08 sets that CPU's IPIs (bit 0 "other", bit 31 "self")
//!   where the local view sends them.
//! - Every other word reads 0 and ignores a write. A version 1 AIC on a
//!   real M1 has more (the counter mirror at 0x8020): no guest that this
//!   card runs reads it (D7).
//!
//! The CPU that accesses the controller is the one that its thread says it
//! runs ([`crate::gic::set_current_cpu`]).

use std::sync::Arc;

use parking_lot::Mutex;

use crate::{BusDevice, DeviceError, IrqLine, Resettable, Snapshot};

/// The size of the register block (`reg` of the Linux node).
pub const SIZE: u64 = 0x8000;
/// The IRQs of the T8103's AIC (H4).
pub const IRQS: usize = 896;
/// The most CPUs: the target masks and `IPI_SEND` have a bit for each.
pub const MAX_CPUS: usize = 8;
const WORDS: usize = IRQS / 32;

pub const INFO: u64 = 0x0004;
pub const CONFIG: u64 = 0x0010;
pub const WHOAMI: u64 = 0x2000;
pub const EVENT: u64 = 0x2004;
pub const IPI_SEND: u64 = 0x2008;
pub const IPI_ACK: u64 = 0x200c;
pub const IPI_MASK_SET: u64 = 0x2024;
pub const IPI_MASK_CLR: u64 = 0x2028;
pub const TARGET_CPU: u64 = 0x3000;
pub const SW_SET: u64 = 0x4000;
pub const SW_CLR: u64 = 0x4080;
pub const MASK_SET: u64 = 0x4100;
pub const MASK_CLR: u64 = 0x4180;
pub const HW_STATE: u64 = 0x4200;
/// The per-CPU views: `CPU_VIEW + cpu * CPU_VIEW_STRIDE`.
pub const CPU_VIEW: u64 = 0x5000;
pub const CPU_VIEW_STRIDE: u64 = 0x80;

/// The bits of the IPI registers.
pub const IPI_OTHER: u32 = 1 << 0;
pub const IPI_SELF: u32 = 1 << 31;
/// The type field of `EVENT`.
pub const EVENT_IRQ: u32 = 1 << 16;
pub const EVENT_IPI: u32 = 4 << 16;

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
struct Cpu {
    /// The pending IPIs, in the bits of `IPI_ACK`.
    ipi: u32,
    /// The masked IPIs.
    ipi_mask: u32,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct State {
    config: u32,
    hw: [u32; WORDS],
    sw: [u32; WORDS],
    mask: [u32; WORDS],
    /// Edges latched by [`Aic::pulse_irq`] (card Z21): the message
    /// interrupts of the PCIe ports. The read of `EVENT` that takes the IRQ
    /// clears its bit. Absent from an older snapshot, which had none.
    #[serde(default)]
    edge: [u32; WORDS],
    target: Vec<u32>,
    cpus: Vec<Cpu>,
    /// The levels given to the IRQ lines last: no part of a snapshot.
    #[serde(skip)]
    levels: Vec<Option<bool>>,
}

impl State {
    fn new(cpus: usize) -> Self {
        Self {
            config: 0,
            hw: [0; WORDS],
            sw: [0; WORDS],
            // Every IRQ and IPI is masked at reset, and targets no CPU.
            mask: [u32::MAX; WORDS],
            edge: [0; WORDS],
            target: vec![0; IRQS],
            cpus: vec![
                Cpu {
                    ipi: 0,
                    ipi_mask: IPI_OTHER | IPI_SELF,
                };
                cpus
            ],
            levels: vec![None; cpus],
        }
    }
}

/// The AIC of an M1 with `cpus` CPUs.
pub struct Aic {
    state: State,
    lines: Vec<Arc<dyn IrqLine>>,
}

impl Aic {
    /// The controller, with the IRQ line of each CPU.
    pub fn new(lines: Vec<Arc<dyn IrqLine>>) -> Self {
        assert!(
            (1..=MAX_CPUS).contains(&lines.len()),
            "an AIC has 1 to {MAX_CPUS} CPUs"
        );
        let mut aic = Self {
            state: State::new(lines.len()),
            lines,
        };
        aic.update();
        aic
    }

    fn cpus(&self) -> usize {
        self.lines.len()
    }

    /// The input of IRQ `irq`, for the device whose line it is.
    pub fn irq_line(aic: &Arc<Mutex<Aic>>, irq: usize) -> Arc<dyn IrqLine> {
        assert!(irq < IRQS, "the AIC has {IRQS} IRQs");
        Arc::new(Input {
            aic: aic.clone(),
            irq,
        })
    }

    /// Set the hardware level of IRQ `irq`.
    pub fn set_irq(&mut self, irq: usize, high: bool) {
        let (word, bit) = (irq / 32, 1u32 << (irq % 32));
        if high {
            self.state.hw[word] |= bit;
        } else {
            self.state.hw[word] &= !bit;
        }
        self.update();
    }

    /// Latch an edge on IRQ `irq`: it is pending, as if its level were
    /// high, until a read of `EVENT` takes it (card Z21). A pulse while the
    /// IRQ is masked stays latched and is taken once it is unmasked.
    pub fn pulse_irq(&mut self, irq: usize) {
        if irq < IRQS {
            self.state.edge[irq / 32] |= 1 << (irq % 32);
            self.update();
        }
    }

    /// The first IRQ pending at `cpu`, by number.
    fn pending_irq(&self, cpu: usize) -> Option<usize> {
        let state = &self.state;
        for word in 0..WORDS {
            let mut bits = (state.hw[word] | state.sw[word] | state.edge[word]) & !state.mask[word];
            while bits != 0 {
                let irq = word * 32 + bits.trailing_zeros() as usize;
                if state.target[irq] & (1 << cpu) != 0 {
                    return Some(irq);
                }
                bits &= bits - 1;
            }
        }
        None
    }

    fn pending_ipi(&self, cpu: usize) -> u32 {
        let cpu = &self.state.cpus[cpu];
        cpu.ipi & !cpu.ipi_mask
    }

    /// Whether the IRQ line of `cpu` is high.
    pub fn line(&self, cpu: usize) -> bool {
        self.pending_ipi(cpu) != 0 || self.pending_irq(cpu).is_some()
    }

    /// Give each IRQ line its level, and change only the lines that move.
    fn update(&mut self) {
        for cpu in 0..self.cpus() {
            let level = self.line(cpu);
            if self.state.levels[cpu] != Some(level) {
                self.state.levels[cpu] = Some(level);
                self.lines[cpu].set_level(level);
            }
        }
    }

    /// A read of `EVENT` by `cpu`: the event, which the read masks.
    fn take_event(&mut self, cpu: usize) -> u32 {
        let event = if let Some(irq) = self.pending_irq(cpu) {
            self.state.mask[irq / 32] |= 1 << (irq % 32);
            self.state.edge[irq / 32] &= !(1 << (irq % 32));
            EVENT_IRQ | irq as u32
        } else {
            let pending = self.pending_ipi(cpu);
            if pending & IPI_OTHER != 0 {
                self.state.cpus[cpu].ipi_mask |= IPI_OTHER;
                EVENT_IPI | 1
            } else if pending & IPI_SELF != 0 {
                self.state.cpus[cpu].ipi_mask |= IPI_SELF;
                EVENT_IPI | 2
            } else {
                0
            }
        };
        self.update();
        event
    }

    /// A read of the IPI and event block of `cpu` at `offset` (0 to 0x7f).
    fn view_read(&mut self, cpu: usize, offset: u64) -> u32 {
        let state = &self.state.cpus[cpu];
        match offset {
            0x00 => cpu as u32,
            0x04 => self.take_event(cpu),
            0x0c => state.ipi,
            0x24 | 0x28 => state.ipi_mask,
            _ => 0,
        }
    }

    /// A write of the block of `cpu`. `local`: the view of the CPU that
    /// writes, where 0x08 sends IPIs to others.
    fn view_write(&mut self, cpu: usize, offset: u64, value: u32, local: bool) {
        let bits = value & (IPI_OTHER | IPI_SELF);
        match offset {
            0x08 if local => {
                for target in 0..self.cpus() {
                    if value & (1 << target) != 0 {
                        self.state.cpus[target].ipi |= IPI_OTHER;
                    }
                }
                if value & IPI_SELF != 0 {
                    self.state.cpus[cpu].ipi |= IPI_SELF;
                }
            }
            0x08 => self.state.cpus[cpu].ipi |= bits,
            0x0c => self.state.cpus[cpu].ipi &= !bits,
            0x24 => self.state.cpus[cpu].ipi_mask |= bits,
            0x28 => self.state.cpus[cpu].ipi_mask &= !bits,
            _ => return,
        }
        self.update();
    }

    /// A read of the register at `offset` by `cpu`.
    pub fn read_register(&mut self, cpu: usize, offset: u64) -> u32 {
        let cpu = cpu.min(self.cpus() - 1);
        let state = &self.state;
        let word = |base: u64| ((offset - base) / 4) as usize;
        match offset {
            INFO => IRQS as u32,
            CONFIG => state.config,
            0x2000..0x2080 => self.view_read(cpu, offset - 0x2000),
            TARGET_CPU..SW_SET => state.target.get(word(TARGET_CPU)).copied().unwrap_or(0),
            SW_SET..SW_CLR => state.sw.get(word(SW_SET)).copied().unwrap_or(0),
            SW_CLR..MASK_SET => state.sw.get(word(SW_CLR)).copied().unwrap_or(0),
            MASK_SET..MASK_CLR => state.mask.get(word(MASK_SET)).copied().unwrap_or(0),
            MASK_CLR..HW_STATE => state.mask.get(word(MASK_CLR)).copied().unwrap_or(0),
            HW_STATE..0x4280 => state.hw.get(word(HW_STATE)).copied().unwrap_or(0),
            CPU_VIEW..0x5400 => {
                let target = ((offset - CPU_VIEW) / CPU_VIEW_STRIDE) as usize;
                if target < self.cpus() {
                    self.view_read(target, offset % CPU_VIEW_STRIDE)
                } else {
                    0
                }
            }
            _ => 0,
        }
    }

    /// A write of the register at `offset` by `cpu`.
    pub fn write_register(&mut self, cpu: usize, offset: u64, value: u32) {
        let cpu = cpu.min(self.cpus() - 1);
        let word = |base: u64| ((offset - base) / 4) as usize;
        let all_cpus = (1u32 << self.cpus()) - 1;
        match offset {
            CONFIG => self.state.config = value,
            0x2000..0x2080 => return self.view_write(cpu, offset - 0x2000, value, true),
            TARGET_CPU..SW_SET => {
                if let Some(target) = self.state.target.get_mut(word(TARGET_CPU)) {
                    *target = value & all_cpus;
                }
            }
            SW_SET..SW_CLR => {
                if let Some(sw) = self.state.sw.get_mut(word(SW_SET)) {
                    *sw |= value;
                }
            }
            SW_CLR..MASK_SET => {
                if let Some(sw) = self.state.sw.get_mut(word(SW_CLR)) {
                    *sw &= !value;
                }
            }
            MASK_SET..MASK_CLR => {
                if let Some(mask) = self.state.mask.get_mut(word(MASK_SET)) {
                    *mask |= value;
                }
            }
            MASK_CLR..HW_STATE => {
                if let Some(mask) = self.state.mask.get_mut(word(MASK_CLR)) {
                    *mask &= !value;
                }
                // A debug aid of a trace run (card #2738): which lines a
                // guest's drivers take.
                if log::log_enabled!(log::Level::Debug) {
                    let first = 32 * word(MASK_CLR);
                    let lines: Vec<usize> = (0..32)
                        .filter(|bit| value >> bit & 1 != 0)
                        .map(|bit| first + bit)
                        .collect();
                    log::debug!("aic: the guest unmasks the lines {lines:?}");
                }
            }
            CPU_VIEW..0x5400 => {
                let target = ((offset - CPU_VIEW) / CPU_VIEW_STRIDE) as usize;
                if target < self.cpus() {
                    self.view_write(target, offset % CPU_VIEW_STRIDE, value, false);
                }
                return;
            }
            _ => return,
        }
        self.update();
    }
}

struct Input {
    aic: Arc<Mutex<Aic>>,
    irq: usize,
}

impl IrqLine for Input {
    fn set_level(&self, high: bool) {
        self.aic.lock().set_irq(self.irq, high);
    }
}

/// The register block of an [`Aic`] on the bus.
pub struct AicRegisters(pub Arc<Mutex<Aic>>);

impl BusDevice for AicRegisters {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let value = self
            .0
            .lock()
            .read_register(crate::gic::current_cpu(), offset & !3)
            .to_le_bytes();
        for (byte, value) in data
            .iter_mut()
            .zip(value.iter().chain(std::iter::repeat(&0)))
        {
            *byte = *value;
        }
        log::trace!(
            "aic: read +{offset:#x} {} bytes {:#x}",
            data.len(),
            u32::from_le_bytes(value)
        );
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        let mut value = [0; 4];
        for (value, byte) in value.iter_mut().zip(data) {
            *value = *byte;
        }
        log::trace!(
            "aic: write +{offset:#x} {} bytes {:#x}",
            data.len(),
            u32::from_le_bytes(value)
        );
        self.0.lock().write_register(
            crate::gic::current_cpu(),
            offset & !3,
            u32::from_le_bytes(value),
        );
    }
}

impl Resettable for Aic {
    fn reset(&mut self) -> Result<(), DeviceError> {
        // The levels of the devices stay: they reset themselves, and say so.
        // A latched edge is lost with the rest of the controller's state.
        let hw = self.state.hw;
        self.state = State::new(self.cpus());
        self.state.hw = hw;
        self.update();
        Ok(())
    }
}

/// The whole state of the controller with the levels of its inputs (card
/// Z5). The IRQ lines of the CPUs take the restored state.
impl Snapshot for Aic {
    fn state_id(&self) -> String {
        "apple/aic".into()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        super::save_json(&self.state_id(), &self.state)
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        let mut restored: State = super::load_json(&self.state_id(), state)?;
        if restored.target.len() != IRQS || restored.cpus.len() != self.cpus() {
            return Err(DeviceError::State(
                "apple/aic: the snapshot has another count of IRQs or CPUs".into(),
            ));
        }
        restored.levels = vec![None; self.cpus()];
        self.state = restored;
        self.update();
        Ok(())
    }
}

#[cfg(test)]
mod tests;
