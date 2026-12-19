//! The interrupts of the Apple M1's GPIO pin controller (phase asahi, card
//! #1555, Z13's F3): `pinctrl_ap`, `apple,pinctrl` at `0x2_3c10_0000` in
//! `t8103.dtsi`, until now a register file of card Z2. A device whose
//! interrupt is a pin of this controller reaches the AIC through it: the
//! two type C port controllers, `usb-pd@38` and `usb-pd@3f`, both on pin
//! 106, level low (`t8103-jxxx.dtsi`).
//!
//! Sources: W4, Linux's `drivers/pinctrl/pinctrl-apple-gpio.c` (a 32-bit
//! register per pin at `4 * pin` with the data bit 0, the mode in bits 3:1,
//! the input enable bit 9 and the interrupt group in bits 18:16; the modes
//! of an input pin, off 7, level high 2, level low 3, rising 4, falling 5,
//! both 6, and output 1; the pending bits of group `g` at `0x800 + 0x40 *
//! g + 4 * (pin / 32)`, one bit per pin, cleared by a write of one; one
//! parent interrupt per group, the AIC IRQs 190 to 196 of the node in
//! `t8103.dtsi`). Read for facts, nothing copied.
//!
//! What the model does:
//!
//! - Every register keeps what is written, as the register file did (marks
//!   D for the pins that no device drives).
//! - A pin that a device drives ([`Pinctrl::open_drain`]) is an open-drain
//!   line with a pull-up: it is low while any of its sources asserts, else
//!   high. Its data bit reads that level while the pin is not an output.
//! - A driven pin whose mode is an interrupt mode sets its pending bit in
//!   the group that its register names: a level mode while the level
//!   holds, again after a clear, an edge mode at the edge. The mode off
//!   sets none and leaves a pending bit as it is.
//! - The parent interrupt of a group is high while a pending bit of the
//!   group is set.
//! - The two pins of an I2C bus ([`Pinctrl::pull_up`], card #2757) are
//!   such lines with no source: the bus is idle, and the macOS 13.5 driver
//!   reads its lines as pins before its first transfer (TR).
//! - The levels of the pins are of the devices that drive them: a reset
//!   clears the registers and keeps the levels.
//! - A pin that drives a device ([`Pinctrl::output`], card #2784) tells
//!   it its level at each change: the data bit while the pin's mode is
//!   output, else high, as a line with a pull-up that nothing drives
//!   (mark D for the pull-up). The chip select of the NOR flash is such a
//!   pin: the macOS 13.5 driver of the SPI controller makes it an output
//!   and lowers it around each transfer (TR).

use std::collections::BTreeMap;
use std::sync::Arc;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use super::regfile::RegisterFile;
use crate::{BusDevice, DeviceError, IrqLine, Resettable, Snapshot};

/// The block of `pinctrl_ap`.
pub const SIZE: u64 = 0x10_0000;
/// The interrupt groups of `pinctrl_ap`: its seven parent interrupts.
pub const GROUPS: usize = 7;
/// The pending bits of the groups, and the room of each group.
pub const IRQ_BASE: u64 = 0x800;
pub const IRQ_STRIDE: u64 = 0x40;

/// The fields of a pin's register (W4).
pub const DATA: u32 = 1 << 0;
pub const MODE_SHIFT: u32 = 1;
pub const MODE_MASK: u32 = 7 << MODE_SHIFT;
pub const INPUT_ENABLE: u32 = 1 << 9;
pub const GROUP_SHIFT: u32 = 16;
pub const GROUP_MASK: u32 = 7 << GROUP_SHIFT;

/// The modes of a pin.
pub const MODE_OUT: u32 = 1;
pub const MODE_IRQ_HIGH: u32 = 2;
pub const MODE_IRQ_LOW: u32 = 3;
pub const MODE_IRQ_RISING: u32 = 4;
pub const MODE_IRQ_FALLING: u32 = 5;
pub const MODE_IRQ_BOTH: u32 = 6;
pub const MODE_IRQ_OFF: u32 = 7;

/// The register of a pin.
pub const fn pin_register(pin: u32) -> u64 {
    4 * pin as u64
}

/// The word of the pending bits of `pin` in group `group`.
pub const fn pending_register(group: usize, pin: u32) -> u64 {
    IRQ_BASE + IRQ_STRIDE * group as u64 + 4 * (pin / 32) as u64
}

/// The pins that devices drive.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Wires {
    /// Each driven pin and the sources that pull it low, one bit each.
    low: BTreeMap<u32, u32>,
    /// Each driven pin's level when the pending bits were last computed,
    /// for the edges.
    level: BTreeMap<u32, bool>,
}

impl Wires {
    fn level(&self, pin: u32) -> bool {
        self.low.get(&pin).is_none_or(|sources| *sources == 0)
    }
}

/// What a snapshot keeps: the registers, and the pins' levels.
#[derive(Serialize, Deserialize)]
struct Saved {
    file: Vec<u8>,
    wires: Wires,
}

/// What a pin of the controller drives: called with the level of the pin
/// at each change.
pub type Output = Arc<dyn Fn(bool) + Send + Sync>;

/// A pin controller with the interrupts of its driven pins.
pub struct Pinctrl {
    file: RegisterFile,
    wires: Wires,
    /// Each pin that drives a device, what it drives, and the level that
    /// the device was last told.
    outputs: Vec<(u32, Output, bool)>,
    /// The parent interrupt of each group.
    lines: Vec<Arc<dyn IrqLine>>,
    id: String,
}

impl Pinctrl {
    /// A controller of `size` bytes whose group `g` raises `lines[g]`, with
    /// `id` the key of its snapshot section.
    pub fn new(size: u64, lines: Vec<Arc<dyn IrqLine>>, id: impl Into<String>) -> Self {
        let id = id.into();
        Self {
            file: RegisterFile::named(size, id.clone()),
            wires: Wires::default(),
            outputs: Vec::new(),
            lines,
            id,
        }
    }

    /// The interrupt output of a device on `pin`: an open-drain line with
    /// the source bit `source`, which pulls the pin low while it is high.
    pub fn open_drain(pinctrl: &Arc<Mutex<Self>>, pin: u32, source: u32) -> Arc<dyn IrqLine> {
        {
            let mut controller = pinctrl.lock();
            controller.wires.low.entry(pin).or_insert(0);
            controller.wires.level.entry(pin).or_insert(true);
        }
        Arc::new(OpenDrain {
            pinctrl: pinctrl.clone(),
            pin,
            bit: 1 << source,
        })
    }

    /// A pin on a line with a pull-up that no device of the machine pulls
    /// low, as the two lines of an idle I2C bus (card #2757): its data bit
    /// reads 1 while the pin is not an output.
    pub fn pull_up(&mut self, pin: u32) {
        self.wires.low.entry(pin).or_insert(0);
        self.wires.level.entry(pin).or_insert(true);
    }

    /// Wire `pin` to a device that it drives: `sink` gets the level of
    /// the pin at each change, from high, the level of a pin that is no
    /// output.
    pub fn output(&mut self, pin: u32, sink: Output) {
        self.outputs.push((pin, sink, true));
        self.tell_outputs();
    }

    /// Tell each driven device the level of its pin where it changed.
    fn tell_outputs(&mut self) {
        for at in 0..self.outputs.len() {
            let register = self.word(pin_register(self.outputs[at].0));
            let level = (register & MODE_MASK) >> MODE_SHIFT != MODE_OUT || register & DATA != 0;
            let (_, sink, told) = &mut self.outputs[at];
            if *told != level {
                *told = level;
                sink(level);
            }
        }
    }

    /// The level of `pin`: low while a source pulls it.
    pub fn level(&self, pin: u32) -> bool {
        self.wires.level(pin)
    }

    /// Whether the parent interrupt of `group` is high.
    pub fn group_pending(&self, group: usize) -> bool {
        (0..IRQ_STRIDE / 4)
            .any(|word| self.word(IRQ_BASE + IRQ_STRIDE * group as u64 + 4 * word) != 0)
    }

    fn drive(&mut self, pin: u32, bit: u32, asserted: bool) {
        let sources = self.wires.low.entry(pin).or_insert(0);
        if asserted {
            *sources |= bit;
        } else {
            *sources &= !bit;
        }
        self.update();
    }

    fn word(&self, offset: u64) -> u32 {
        // Words are 4-aligned: the half of the aligned 64-bit word.
        (self.file.read_u64(offset & !7) >> ((offset & 4) * 8)) as u32
    }

    fn set_word(&mut self, offset: u64, value: u32) {
        self.file.write(offset, &value.to_le_bytes());
    }

    fn in_pending(&self, offset: u64) -> bool {
        (IRQ_BASE..IRQ_BASE + IRQ_STRIDE * self.lines.len() as u64).contains(&offset)
    }

    /// Latch the pending bits of the driven pins and set the groups'
    /// interrupts.
    fn update(&mut self) {
        let pins: Vec<u32> = self.wires.level.keys().copied().collect();
        for pin in pins {
            let level = self.wires.level(pin);
            let previous = self.wires.level.insert(pin, level).unwrap_or(true);
            let register = self.word(pin_register(pin));
            let raised = match (register & MODE_MASK) >> MODE_SHIFT {
                MODE_IRQ_HIGH => level,
                MODE_IRQ_LOW => !level,
                MODE_IRQ_RISING => level && !previous,
                MODE_IRQ_FALLING => !level && previous,
                MODE_IRQ_BOTH => level != previous,
                _ => false,
            };
            let group = ((register & GROUP_MASK) >> GROUP_SHIFT) as usize;
            if raised && group < self.lines.len() {
                let offset = pending_register(group, pin);
                let word = self.word(offset);
                self.set_word(offset, word | 1 << (pin % 32));
            }
        }
        for (group, line) in self.lines.iter().enumerate() {
            line.set_level(self.group_pending(group));
        }
    }
}

impl BusDevice for Pinctrl {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        self.file.read(offset, data);
        // The data bit of a driven pin that is not an output is its level.
        for (index, byte) in data.iter_mut().enumerate() {
            let at = offset + index as u64;
            if at >= IRQ_BASE || !at.is_multiple_of(4) {
                continue;
            }
            let pin = (at / 4) as u32;
            if !self.wires.level.contains_key(&pin) {
                continue;
            }
            let register = self.word(at);
            if (register & MODE_MASK) >> MODE_SHIFT == MODE_OUT {
                continue;
            }
            if self.wires.level(pin) {
                *byte |= DATA as u8;
            } else {
                *byte &= !(DATA as u8);
            }
        }
        log::trace!("{}: read +{offset:#x} {:x?}", self.id, data);
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        log::trace!("{}: write +{offset:#x} {:x?}", self.id, data);
        if self.in_pending(offset) {
            // A one clears the pending bit.
            let mut bytes = vec![0; data.len()];
            self.file.read(offset, &mut bytes);
            for (byte, clear) in bytes.iter_mut().zip(data) {
                *byte &= !clear;
            }
            self.file.write(offset, &bytes);
        } else {
            self.file.write(offset, data);
        }
        self.update();
        self.tell_outputs();
    }
}

impl Resettable for Pinctrl {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.file.reset()?;
        self.update();
        self.tell_outputs();
        Ok(())
    }
}

/// The registers and the levels of the driven pins (card #1555).
impl Snapshot for Pinctrl {
    fn state_id(&self) -> String {
        self.id.clone()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        super::save_json(
            &self.id,
            &Saved {
                file: self.file.save_state()?,
                wires: self.wires.clone(),
            },
        )
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        let saved: Saved = super::load_json(&self.id, state)?;
        if saved
            .wires
            .low
            .keys()
            .chain(saved.wires.level.keys())
            .any(|pin| pin_register(*pin) >= IRQ_BASE)
        {
            return Err(DeviceError::State(format!(
                "{}: a pin outside the block",
                self.id
            )));
        }
        self.file.restore_state(&saved.file)?;
        self.wires = saved.wires;
        for (group, line) in self.lines.iter().enumerate() {
            line.set_level(self.group_pending(group));
        }
        self.tell_outputs();
        Ok(())
    }
}

/// The interrupt output of one device on a pin.
struct OpenDrain {
    pinctrl: Arc<Mutex<Pinctrl>>,
    pin: u32,
    bit: u32,
}

impl IrqLine for OpenDrain {
    fn set_level(&self, high: bool) {
        self.pinctrl.lock().drive(self.pin, self.bit, high);
    }
}

#[cfg(test)]
mod tests;
