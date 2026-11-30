//! The CLINT of the riscv64 `virt` machine (DESIGN.md V2b): per hart a
//! software interrupt bit (`msip`) and a timer compare value (`mtimecmp`),
//! and one `mtime` at 10 MHz that is the clock of the guest (G7a).
//!
//! Sources: what QEMU 11.1.3 presents and answers (L10): its memory tree
//! places the software interrupts at 0 and the machine timer at 0x4000,
//! with `mtime` at 0xbff8, and the probes of
//! `docs/hwref/riscv-virt-devices-oracle.json` (runs `clint-swi` and
//! `clint-mtimer`) pin the registers. No other text was read.
//!
//! - A register takes accesses of 4 and 8 bytes. A narrower access reads
//!   zero and writes nothing.
//! - The timer line of a hart is `mtime >= mtimecmp`, looked at when its
//!   `mtimecmp` or `mtime` is written and, from then on, as the time
//!   passes. After a reset nothing has been written, and the line stays low
//!   although both read zero.
//! - A write of `mtime` moves the clock of every hart.
//!
//! The device has no thread. The time comes from a [`Clock`] in
//! nanoseconds, which stands still while the machine is paused. The owner
//! calls [`Clint::tick`] when a [`Clint::deadline`] has come.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use super::{half, restore_json, save_json, set_half, word_read, word_write};
use crate::pl031::Clock;
use crate::{BusDevice, DeviceError, IrqLine, Resettable, Snapshot};

/// The size of the register block in the device tree.
pub const SIZE: u64 = 0x1_0000;
/// The frequency of `mtime`: the `timebase-frequency` of the device tree.
pub const FREQUENCY: u64 = 10_000_000;
const NS_PER_TICK: u64 = 1_000_000_000 / FREQUENCY;

const MTIMECMP: u64 = 0x4000;
const MTIME: u64 = 0xbff8;
/// The end of the ACLINT's machine timer.
const END: u64 = 0xc000;

/// The two lines of one hart that the CLINT drives.
#[derive(Clone)]
pub struct HartLines {
    /// The machine software interrupt (MSIP).
    pub software: Arc<dyn IrqLine>,
    /// The machine timer interrupt (MTIP).
    pub timer: Arc<dyn IrqLine>,
}

#[derive(Clone, Default)]
struct Hart {
    msip: bool,
    mtimecmp: u64,
    /// Whether the timer has been looked at since the reset.
    armed: bool,
    software_level: Option<bool>,
    timer_level: Option<bool>,
}

pub struct Clint {
    clock: Arc<dyn Clock>,
    /// `mtime` is this plus the ticks of the clock.
    offset: AtomicU64,
    harts: Mutex<Vec<Hart>>,
    lines: Vec<HartLines>,
}

impl Clint {
    /// A CLINT for one hart per entry of `lines`.
    pub fn new(clock: Arc<dyn Clock>, lines: Vec<HartLines>) -> Arc<Self> {
        let clint = Arc::new(Self {
            clock,
            offset: AtomicU64::new(0),
            harts: Mutex::new(vec![Hart::default(); lines.len()]),
            lines,
        });
        clint.update(&mut clint.harts.lock());
        clint
    }

    fn ticks(&self) -> u64 {
        self.clock.now_ns() / NS_PER_TICK
    }

    /// `mtime` now: what the `time` CSR of every hart reads.
    pub fn mtime(&self) -> u64 {
        self.ticks()
            .wrapping_add(self.offset.load(Ordering::SeqCst))
    }

    fn set_mtime(&self, value: u64) {
        self.offset
            .store(value.wrapping_sub(self.ticks()), Ordering::SeqCst);
    }

    /// The time of the clock now, in nanoseconds.
    pub fn now_ns(&self) -> u64 {
        self.clock.now_ns()
    }

    /// Drive every timer line whose compare value the time has reached.
    pub fn tick(&self) {
        self.update(&mut self.harts.lock());
    }

    /// The time of the clock, in nanoseconds, at which the timer line of
    /// `hart` rises, when it is low and armed.
    pub fn deadline(&self, hart: usize) -> Option<u64> {
        let harts = self.harts.lock();
        let hart = harts.get(hart)?;
        let mtime = self.mtime();
        if !hart.armed || mtime >= hart.mtimecmp {
            return None;
        }
        let ticks = hart.mtimecmp - mtime;
        Some(
            self.clock
                .now_ns()
                .saturating_add(ticks.saturating_mul(NS_PER_TICK)),
        )
    }

    fn update(&self, harts: &mut [Hart]) {
        let mtime = self.mtime();
        for (hart, lines) in harts.iter_mut().zip(&self.lines) {
            let timer = hart.armed && mtime >= hart.mtimecmp;
            if hart.timer_level != Some(timer) {
                hart.timer_level = Some(timer);
                lines.timer.set_level(timer);
            }
            if hart.software_level != Some(hart.msip) {
                hart.software_level = Some(hart.msip);
                lines.software.set_level(hart.msip);
            }
        }
    }

    fn read_register(&self, offset: u64) -> u32 {
        let harts = self.harts.lock();
        match offset {
            0..MTIMECMP => harts
                .get((offset / 4) as usize)
                .map_or(0, |hart| u32::from(hart.msip)),
            MTIME..END => half(self.mtime(), offset),
            MTIMECMP..MTIME => harts
                .get(((offset - MTIMECMP) / 8) as usize)
                .map_or(0, |hart| half(hart.mtimecmp, offset)),
            _ => 0,
        }
    }

    fn write_register(&self, offset: u64, value: u32) {
        let mut harts = self.harts.lock();
        match offset {
            0..MTIMECMP => {
                if let Some(hart) = harts.get_mut((offset / 4) as usize) {
                    hart.msip = value & 1 != 0;
                }
            }
            MTIME..END => {
                self.set_mtime(set_half(self.mtime(), offset, value));
                for hart in harts.iter_mut() {
                    hart.armed = true;
                }
            }
            MTIMECMP..MTIME => {
                if let Some(hart) = harts.get_mut(((offset - MTIMECMP) / 8) as usize) {
                    hart.mtimecmp = set_half(hart.mtimecmp, offset, value);
                    hart.armed = true;
                }
            }
            _ => {}
        }
        self.update(&mut harts);
    }
}

/// The section of a CLINT in a snapshot: its layout, version 1.
const SNAPSHOT_MAGIC: &[u8; 5] = b"CLNT\x01";

/// The section key of the CLINT.
pub const STATE_ID: &str = "riscv-clint";

/// What a snapshot keeps of one hart of a CLINT.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedHart {
    msip: bool,
    mtimecmp: u64,
    armed: bool,
}

/// What a snapshot keeps of a CLINT (card C9): the offset of `mtime` from
/// the clock, and the registers of each hart. The clock itself is the
/// machine's, which a restore puts back first, so `mtime` reads what it
/// read at the save.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    offset: u64,
    harts: Vec<SavedHart>,
}

impl Snapshot for ClintRegisters {
    fn state_id(&self) -> String {
        STATE_ID.into()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        let harts = self.0.harts.lock();
        save_json(
            SNAPSHOT_MAGIC,
            &Saved {
                offset: self.0.offset.load(Ordering::SeqCst),
                harts: harts
                    .iter()
                    .map(|hart| SavedHart {
                        msip: hart.msip,
                        mtimecmp: hart.mtimecmp,
                        armed: hart.armed,
                    })
                    .collect(),
            },
        )
    }

    /// The lines are driven again from the restored registers and the
    /// time of the clock.
    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceError> {
        let saved: Saved = restore_json(STATE_ID, SNAPSHOT_MAGIC, bytes)?;
        let mut harts = self.0.harts.lock();
        if saved.harts.len() != harts.len() {
            return Err(DeviceError::State(format!(
                "{STATE_ID}: the snapshot has {} harts, and this CLINT {}",
                saved.harts.len(),
                harts.len()
            )));
        }
        self.0.offset.store(saved.offset, Ordering::SeqCst);
        for (hart, saved) in harts.iter_mut().zip(saved.harts) {
            *hart = Hart {
                msip: saved.msip,
                mtimecmp: saved.mtimecmp,
                armed: saved.armed,
                software_level: None,
                timer_level: None,
            };
        }
        self.0.update(&mut harts);
        Ok(())
    }
}

/// The registers of a [`Clint`] on the bus.
pub struct ClintRegisters(pub Arc<Clint>);

impl BusDevice for ClintRegisters {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        word_read(offset, data, |offset| self.0.read_register(offset));
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        word_write(offset, data, |offset, value| {
            self.0.write_register(offset, value)
        });
    }
}

impl Resettable for ClintRegisters {
    /// The bits and the compare values go back to zero. `mtime` is the
    /// clock of the machine and goes on.
    fn reset(&mut self) -> Result<(), DeviceError> {
        let mut harts = self.0.harts.lock();
        for hart in harts.iter_mut() {
            *hart = Hart {
                software_level: hart.software_level,
                timer_level: hart.timer_level,
                ..Hart::default()
            };
        }
        self.0.update(&mut harts);
        Ok(())
    }
}
