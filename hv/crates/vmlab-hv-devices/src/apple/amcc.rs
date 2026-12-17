//! The lock block of the M1's memory controller (phase macos-m1, card
//! #2684, MS1 Q1 O1): the registers that `/chosen/lock-regs/amcc` and its
//! child `amcc-ctrr-a` describe, through which the kernel of macOS keeps
//! its read-only region (CTRR) in the memory controller and locks it.
//!
//! **Sources.** The layout, [`M1`], is the reading of a real M1
//! (MacBookPro17,1, board J293, macOS 26.6 25G72), read with `ioreg` from
//! the `/chosen/lock-regs` subtree that iBoot leaves, on 2026-12-17:
//! register offsets, masks, values and limits, no identity value. The 13.5
//! restore image's tree has the same nodes, empty. The behaviour is the
//! smallest that the trace of the 13.5 kernel needs (T8, the runs of card
//! #2684 in `MS1-REPORT.md`), and every part of it is marked TR (MN5,
//! HM4): no public text describes these registers. The published XNU
//! (T3) names the properties only through the panic of MS1; its
//! `amcc_rorgn_*.c` files are not in the tag. Nothing is copied.
//!
//! **What the model does.** The block is the aperture of [`M1`]:
//! `plane-count` planes `plane-stride` apart, and a broadcast register past
//! them. The trace of the 13.5 kernel up to its next stop (MS1b) reads the
//! lower and the upper limit of each of the four planes, once each, before
//! any write, and touches nothing else of the block: those reads are TR
//! (they return the reset value 0, as no iBoot ran). The other parts follow
//! the description that the reading gives, are TR by the same reading, and
//! wait for a trace that uses them.
//!
//! - In each plane, the four CTRR registers of `amcc-ctrr-a` (the lower
//!   and upper limits, the enable and the lock) keep what is written (TR).
//!   They read 0 at reset.
//! - Once a plane's lock register holds the lock value under its mask, the
//!   four CTRR registers of that plane keep their values and drop a write
//!   (TR): the lock is one-way until a reset.
//! - Each plane's cache status reads the value of `cache-status-reg-value`
//!   under its mask, the state the kernel waits for, and drops a write
//!   (TR).
//! - The broadcast register keeps what is written (TR), and changes
//!   nothing else: no trace shows what a write of it does.
//! - Any other offset reads 0, drops a write, and its first access is
//!   logged: no register is made up beyond what the reading names.
//! - An access is to the 32-bit register that holds its first byte; the
//!   registers are 32 bits wide (the masks of the reading), and an access
//!   of 8 bytes is two registers, low first.
//! - Snapshot and reset: the stored registers, in one section.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::{BusDevice, DeviceError, Resettable, Snapshot};

/// A register as the tree describes it: its offset in a plane (or in the
/// aperture, for the broadcast register), its mask, and the value the
/// kernel writes or waits for under that mask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Field {
    pub offset: u64,
    pub mask: u32,
    pub value: u32,
}

/// The lock block as `/chosen/lock-regs/amcc` and `amcc-ctrr-a` describe
/// it: the properties of the two nodes, by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    /// `aperture-count`, `aperture-phys-addr` and `aperture-size`.
    pub aperture_count: u32,
    pub aperture_phys_addr: u64,
    pub aperture_size: u32,
    /// `plane-count` and `plane-stride`.
    pub plane_count: u32,
    pub plane_stride: u32,
    /// `broadcast-reg-offset`, `-mask` and `-value`: an offset in the
    /// aperture.
    pub broadcast: Field,
    /// `cache-status-reg-offset`, `-mask` and `-value`: an offset in each
    /// plane.
    pub cache_status: Field,
    /// `amcc-ctrr-a`: `lower-limit-reg-offset` and `-mask` (no value).
    pub lower_limit: Field,
    /// `upper-limit-reg-offset` and `-mask` (no value).
    pub upper_limit: Field,
    /// `enable-reg-offset`, `-mask` and `-value`.
    pub enable: Field,
    /// `lock-reg-offset`, `-mask` and `-value`.
    pub lock: Field,
    /// `page-size-shift`: the limits count pages of this size.
    pub page_size_shift: u32,
}

/// The reading of a real M1 (J293, macOS 26.6 25G72, `ioreg`, 2026-12-17).
pub const M1: Layout = Layout {
    aperture_count: 1,
    aperture_phys_addr: 0x2_0000_0000,
    aperture_size: 0x10_4000,
    plane_count: 4,
    plane_stride: 0x4_0000,
    broadcast: Field {
        offset: 0x10_000c,
        mask: 0x1,
        value: 0x1,
    },
    cache_status: Field {
        offset: 0x1c00,
        mask: 0x1f,
        value: 0x0,
    },
    lower_limit: Field {
        offset: 0x680,
        mask: 0xffff_ffff,
        value: 0,
    },
    upper_limit: Field {
        offset: 0x684,
        mask: 0xffff_ffff,
        value: 0,
    },
    enable: Field {
        offset: 0x688,
        mask: 0x1,
        value: 0x1,
    },
    lock: Field {
        offset: 0x68c,
        mask: 0x1,
        value: 0x1,
    },
    page_size_shift: 14,
};

/// The CTRR registers of a plane, in the order of [`Plane`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ctrr {
    Lower,
    Upper,
    Enable,
    Lock,
}

/// What an aligned 32-bit word of the aperture is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Register {
    Ctrr(usize, Ctrr),
    CacheStatus,
    Broadcast,
}

/// The CTRR registers of one plane.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Plane {
    lower: u32,
    upper: u32,
    enable: u32,
    lock: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct State {
    planes: Vec<Plane>,
    broadcast: u32,
}

/// The lock block of one aperture.
pub struct AmccLock {
    layout: Layout,
    state: State,
    /// Offsets with no register whose first access was logged.
    unknown: BTreeSet<u64>,
    /// Registers whose first read or write was logged.
    seen: BTreeSet<(u64, bool)>,
    id: String,
}

impl AmccLock {
    pub fn new(layout: Layout) -> Self {
        Self {
            layout,
            state: State {
                planes: vec![Plane::default(); layout.plane_count as usize],
                broadcast: 0,
            },
            unknown: BTreeSet::new(),
            seen: BTreeSet::new(),
            id: format!("apple/amcc@{:x}", layout.aperture_phys_addr),
        }
    }

    /// The size of the block on the bus: the aperture.
    pub fn size(&self) -> u64 {
        u64::from(self.layout.aperture_size)
    }

    /// Whether the plane's CTRR registers are locked.
    pub fn locked(&self, plane: usize) -> bool {
        self.state
            .planes
            .get(plane)
            .is_some_and(|p| self.is_locked(p))
    }

    fn is_locked(&self, plane: &Plane) -> bool {
        plane.lock & self.layout.lock.mask == self.layout.lock.value & self.layout.lock.mask
    }

    fn register(&self, offset: u64) -> Option<Register> {
        let layout = &self.layout;
        if offset == layout.broadcast.offset {
            return Some(Register::Broadcast);
        }
        let stride = u64::from(layout.plane_stride);
        let plane = (offset / stride) as usize;
        if plane >= layout.plane_count as usize {
            return None;
        }
        let at = offset % stride;
        let ctrr = [
            (layout.lower_limit.offset, Ctrr::Lower),
            (layout.upper_limit.offset, Ctrr::Upper),
            (layout.enable.offset, Ctrr::Enable),
            (layout.lock.offset, Ctrr::Lock),
        ];
        if let Some((_, reg)) = ctrr.iter().find(|(offset, _)| *offset == at) {
            return Some(Register::Ctrr(plane, *reg));
        }
        (at == layout.cache_status.offset).then_some(Register::CacheStatus)
    }

    fn slot(plane: &mut Plane, reg: Ctrr) -> &mut u32 {
        match reg {
            Ctrr::Lower => &mut plane.lower,
            Ctrr::Upper => &mut plane.upper,
            Ctrr::Enable => &mut plane.enable,
            Ctrr::Lock => &mut plane.lock,
        }
    }

    fn trace(&mut self, offset: u64, write: bool) {
        if self.seen.insert((offset, write)) {
            log::info!(
                "apple: the guest {} the memory controller's lock block at offset {offset:#x} \
                 first",
                if write { "writes" } else { "reads" }
            );
        }
    }

    fn unknown(&mut self, offset: u64, write: bool) {
        if self.unknown.insert(offset) {
            log::info!(
                "apple: the guest {} the memory controller's lock block at offset {offset:#x}, \
                 which no property of /chosen/lock-regs names",
                if write { "writes" } else { "reads" }
            );
        }
    }

    /// The 32-bit register at the aligned `offset`.
    fn read_word(&mut self, offset: u64) -> u32 {
        let Some(register) = self.register(offset) else {
            self.unknown(offset, false);
            return 0;
        };
        self.trace(offset, false);
        match register {
            Register::CacheStatus => {
                self.layout.cache_status.value & self.layout.cache_status.mask
            }
            _ => self.peek(offset),
        }
    }

    fn write_word(&mut self, offset: u64, value: u32) {
        let Some(register) = self.register(offset) else {
            self.unknown(offset, true);
            return;
        };
        self.trace(offset, true);
        log::debug!("apple: memory controller lock block {offset:#x} <- {value:#x}");
        match register {
            Register::Broadcast => self.state.broadcast = value,
            Register::CacheStatus => {}
            Register::Ctrr(plane, reg) => {
                if self.is_locked(&self.state.planes[plane]) {
                    log::info!(
                        "apple: the guest writes the CTRR register at offset {offset:#x} of a \
                         locked plane of the memory controller: dropped"
                    );
                    return;
                }
                *Self::slot(&mut self.state.planes[plane], reg) = value;
            }
        }
    }
}

impl BusDevice for AmccLock {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let first = offset & !3;
        let last = (offset + data.len().max(1) as u64 - 1) & !3;
        let mut bytes = Vec::with_capacity((last - first + 4) as usize);
        let mut word = first;
        while word <= last {
            bytes.extend(self.read_word(word).to_le_bytes());
            word += 4;
        }
        let skip = (offset - first) as usize;
        data.copy_from_slice(&bytes[skip..skip + data.len()]);
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        let first = offset & !3;
        let skip = (offset - first) as usize;
        let last = (offset + data.len().max(1) as u64 - 1) & !3;
        let mut word = first;
        while word <= last {
            // A partial write merges into what the register reads.
            let mut bytes = self.peek(word).to_le_bytes();
            for (index, byte) in bytes.iter_mut().enumerate() {
                let at = (word - first) as usize + index;
                if at >= skip && at - skip < data.len() {
                    *byte = data[at - skip];
                }
            }
            self.write_word(word, u32::from_le_bytes(bytes));
            word += 4;
        }
    }
}

impl AmccLock {
    /// What the register at `offset` holds, without logging an access.
    fn peek(&self, offset: u64) -> u32 {
        match self.register(offset) {
            Some(Register::Broadcast) => self.state.broadcast,
            Some(Register::Ctrr(plane, reg)) => {
                let mut plane = self.state.planes[plane];
                *Self::slot(&mut plane, reg)
            }
            Some(Register::CacheStatus) | None => 0,
        }
    }
}

impl Resettable for AmccLock {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.state = State {
            planes: vec![Plane::default(); self.layout.plane_count as usize],
            broadcast: 0,
        };
        Ok(())
    }
}

impl Snapshot for AmccLock {
    fn state_id(&self) -> String {
        self.id.clone()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        super::save_json(&self.id, &self.state)
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        let id = self.id.clone();
        let restored: State = super::load_json(&id, state)?;
        if restored.planes.len() != self.layout.plane_count as usize {
            return Err(DeviceError::State(format!(
                "{id}: {} planes, the block has {}",
                restored.planes.len(),
                self.layout.plane_count
            )));
        }
        self.state = restored;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
