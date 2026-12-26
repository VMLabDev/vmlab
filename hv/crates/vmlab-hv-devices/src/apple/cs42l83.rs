//! The headphone codec of the Apple M1's Mac mini (phase macos-m1, card
//! #3284, step B2 of `SOUND.md`): a Cirrus Logic CS42L83, `codec@48` on the
//! third I2C bus, with its interrupt on pin 183 of `pinctrl_ap`, level low.
//!
//! Sources: W4, Linux's `sound/soc/codecs/cs42l83-i2c.c` (the registers
//! after a reset), `cs42l42.c` and `include/sound/cs42l42.h` (the register
//! numbers, their bits, the chip number, the order of the detection) and
//! the node `codec@48` of `t8103-j274.dts`; DS, Cirrus Logic's data sheet
//! of the CS42L42 (DS1083F8), of which the CS42L83 is a variant: the control
//! port (4.17), plug detection with table 4-25 (4.14), the type of the
//! headset with table 4-22 (4.13), the interrupts with table 4-33 (4.18) and
//! the registers (7.3 to 7.9). Read for facts, nothing copied.
//!
//! What the model does:
//!
//! - The first byte of a write is the pointer: a register number in bits
//!   6:0, and bit 7 lets it move on after each byte. Register 0 of every
//!   page is the page. A pointer that moves past 0x7f comes to the page
//!   register. A register that the sources do not have keeps what is written
//!   and reads 0 before that (mark D).
//! - **A headphone is in the jack at all times**: a plug with three
//!   contacts and a metal barrel, with no microphone. The guest sees it only
//!   through the circuits that it turns on:
//!   - Tip sense (`TIP_SENSE_CTRL` of 0x1b73) gives the level in 0x1b77 and
//!     the event `TIP_SENSE_PLUG` in the first detect status, at once.
//!   - Tip and ring sense with a debounce time (0x1113, 0x1112): both start
//!     when the codec is powered up (`PDN_ALL` of 0x1101) with their circuit
//!     on. After that time the two bits of the pair are set together in
//!     0x1115 and 0x130f, which is "fully plugged" in table 4-25. For a jack
//!     that is wired this way the pair follows the plug only while its
//!     invert bit is set (DS, note in 4.14.4), else it reads "not present".
//!   - The automatic detection of the type (`HSDET_CTRL` of 0x1120 goes to
//!     3) ends at once (mark D: the data sheet gives some 100 µs) with the
//!     type "headphone" and `HSDET_AUTO_DONE`. Both comparators read low.
//!   - The microphone contact is on ground: with the bias on, 0x1b78 says
//!     "below the level" while that detector has power and "short" in the
//!     normal detection mode, and each one's start is an event of the second
//!     detect status.
//!   - The macOS 13.5 driver then sets bit 7 of 0x1b74, unmasks bits 3 and 4
//!     of the second detect status and waits (TR). All three are reserved in
//!     DS. The model takes bit 7 as the start of a measurement of the
//!     microphone contact and raises bit 3 at its end, at once (mark TR for
//!     bit 3, mark D for the meaning). Without it macOS lists no headphones.
//! - An event stays until its status register is read. The interrupt is high
//!   while an event or condition is not masked. The two detect statuses are
//!   at 0x1309 and 0x130a (W4), and at 0x1b7b and 0x1b7c beside their masks
//!   (DS, figure 4-45 for the first; mark D for the second, and that both
//!   places are one register). The macOS 13.5 driver reads them there (TR).
//! - The settings of the detect block take effect only while `LATCH_TO_VP`
//!   of 0x1b75 is set.
//! - Power down is done, the PLL is locked and the load is measured at once
//!   (mark D). The load is 30 ohms (mark D).
//! - Bit 1 of 0x2701 resets the registers.
//! - No sound: the volumes and the serial port only keep their values. The
//!   lock of the sample rate converters reads "no" (step B3).
//!
//! The debounce runs on the counter that the machine gives. The machine
//! calls [`Cs42l83::poll`] at [`Cs42l83::deadline`].

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::i2c::I2cTarget;
use crate::{DeviceError, IrqLine, Resettable, Snapshot};

/// The address on the bus, and the pin of `pinctrl_ap` that it pulls low
/// (W4, the node).
pub const ADDRESS: u8 = 0x48;
pub const IRQ_PIN: u32 = 183;

/// The counter's ticks in a millisecond.
const TICKS_PER_MS: u64 = 24_000;

const DEVID: u16 = 0x1001;
const MCLK_STATUS: u16 = 0x1008;
const MCLK_CTL: u16 = 0x1009;
const PWR_CTL1: u16 = 0x1101;
const PWR_CTL3: u16 = 0x1103;
const OSC_SWITCH: u16 = 0x1107;
const OSC_SWITCH_STATUS: u16 = 0x1109;
const RSENSE_CTL3: u16 = 0x1112;
const TSENSE_CTL: u16 = 0x1113;
const TRSENSE_STATUS: u16 = 0x1115;
const HSDET_CTL2: u16 = 0x1120;
const HS_DET_STATUS: u16 = 0x1124;
const CODEC_STATUS: u16 = 0x1308;
const DET_INT_STATUS1: u16 = 0x1309;
const DET_INT_STATUS2: u16 = 0x130a;
const PLL_LOCK_STATUS: u16 = 0x130e;
const TSRS_PLUG_STATUS: u16 = 0x130f;
const CODEC_INT_MASK: u16 = 0x131b;
const PLL_LOCK_INT_MASK: u16 = 0x131f;
const TSRS_PLUG_INT_MASK: u16 = 0x1320;
const PLL_CTL1: u16 = 0x1501;
const LOAD_DET_RCSTAT: u16 = 0x1925;
const LOAD_DET_DONE: u16 = 0x1926;
const LOAD_DET_EN: u16 = 0x1927;
const TIPSENSE_CTL: u16 = 0x1b73;
const MISC_DET_CTL: u16 = 0x1b74;
const MIC_DET_CTL1: u16 = 0x1b75;
const DET_STATUS1: u16 = 0x1b77;
const DET_STATUS2: u16 = 0x1b78;
const DET_INT1_MASK: u16 = 0x1b79;
const DET_INT2_MASK: u16 = 0x1b7a;
const VP_INT_STATUS1: u16 = 0x1b7b;
const VP_INT_STATUS2: u16 = 0x1b7c;
const SOFT_RESET: u16 = 0x2701;

/// `INTERNAL_FS`, at the same place in the control and the status.
const INTERNAL_FS: u8 = 1 << 1;
const PDN_ALL: u8 = 1 << 0;
const RING_SENSE_PDNB: u8 = 1 << 1;
/// `RS_INV` and `TS_INV`, in their own registers.
const SENSE_INV: u8 = 1 << 7;
const PDN_DONE: u8 = 1 << 0;
const HSDET_AUTO_DONE: u8 = 1 << 1;
const TIP_SENSE_PLUG: u8 = 1 << 6;
const SHORT_DETECTED: u8 = 1 << 0;
const DETECT_FALSE_TRUE: u8 = 1 << 6;
/// The start of the contact measurement in 0x1b74, and its end in the second
/// detect status: bits that the data sheet calls reserved (TR).
const CONTACT_START: u8 = 1 << 7;
const CONTACT_DONE: u8 = 1 << 3;
const TIP_SENSE: u8 = 1 << 7;
const SHORT_TRUE: u8 = 1 << 0;
const HS_TRUE: u8 = 1 << 1;
const PDN_MIC_LVL_DET: u8 = 1 << 0;
const LATCH_TO_VP: u8 = 1 << 7;
const SFT_RST_REBOOT: u8 = 1 << 1;
/// The pairs of 0x1115 and 0x130f, both bits "fully plugged".
const RING_PLUGGED: u8 = 0b0011;
const TIP_PLUGGED: u8 = 0b1100;
/// `HSDET_TYPE`: a headphone (`CS42L42_PLUG_HEADPHONE`), and none found.
const TYPE_HEADPHONE: u8 = 2;
const TYPE_INVALID: u8 = 3;

/// The debounce times of 0x1112 and 0x1113 (DS 7.4.8, 7.4.9).
const DEBOUNCE_MS: [u64; 8] = [0, 125, 250, 500, 750, 1000, 1250, 1500];

/// The registers after a reset that are not 0 (W4: `cs42l83_reg_defaults`),
/// and the chip number.
const DEFAULTS: &[(u16, u8)] = &[
    (DEVID, 0x42),
    (0x1002, 0xa8),
    (0x1003, 0x30),
    (0x1007, 0x10),
    (0x100a, 0xa4),
    (0x100b, 0x70),
    (0x100e, 0x88),
    (0x100f, 0x03),
    (0x1010, 0xb7),
    (PWR_CTL1, 0xff),
    (0x1102, 0x84),
    (PWR_CTL3, 0x20),
    (0x1104, 0x40),
    (RSENSE_CTL3, 0x1b),
    (TSENSE_CTL, 0x1b),
    (0x111f, 0x77),
    (0x1121, 0xf3),
    (0x1205, 0xf9),
    (0x1208, 0x10),
    (0x1316, 0x01),
    (0x1317, 0x0f),
    (0x1318, 0x0f),
    (0x1319, 0x1f),
    (0x131a, 0x0f),
    (CODEC_INT_MASK, 0x03),
    (0x131c, 0x7f),
    (0x131e, 0x01),
    (PLL_LOCK_INT_MASK, 0x01),
    (TSRS_PLUG_INT_MASK, 0x0f),
    (0x1505, 0x40),
    (0x1508, 0x10),
    (0x150a, 0x80),
    (0x151b, 0x03),
    (0x1b70, 0x03),
    (0x1b71, 0xc0),
    (TIPSENSE_CTL, 0x02),
    (MISC_DET_CTL, 0x03),
    (MIC_DET_CTL1, 0x1f),
    (0x1b76, 0x2f),
    (DET_INT1_MASK, 0xe0),
    (DET_INT2_MASK, 0xff),
    (0x1c03, 0xc2),
    (0x1d04, 0x71),
    (0x1f06, 0x02),
    (0x2001, 0x0d),
    (0x2101, 0x07),
    (0x2301, 0x3f),
    (0x2302, 0x3f),
    (0x2303, 0x3f),
    (0x2501, 0x04),
    (0x2502, 0x04),
    (0x2503, 0x8c),
    (0x2504, 0x0e),
    (0x2505, 0x04),
    (0x2506, 0xcc),
    (0x2507, 0x3f),
    (0x2601, 0x40),
    (0x2609, 0x40),
    (0x2801, 0x01),
    (0x2804, 0x42),
    (0x2903, 0x0f),
    (0x2a02, 0x03),
    (0x2a05, 0x03),
    (0x2a08, 0x03),
    (0x2a0b, 0x03),
    (0x2a0e, 0x03),
    (0x2a11, 0x03),
];

/// The debounce of one sense pin.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
enum Sense {
    /// The circuit has no power.
    #[default]
    Off,
    /// The plug is reported at this count.
    Until(u64),
    Plugged,
}

#[derive(Clone, Serialize, Deserialize)]
struct State {
    /// The registers that were written or are not 0 after a reset.
    regs: BTreeMap<u16, u8>,
    page: u8,
    pointer: u8,
    /// The next byte of the write is the pointer.
    addressed: bool,
    ring: Sense,
    tip: Sense,
    /// The settings that the detect block runs with: 0x1b73 and 0x1b74 as
    /// they were when `LATCH_TO_VP` was last set.
    vp_tip: u8,
    vp_detect: u8,
    headset: u8,
    /// The events not yet read, in the bits of their status registers.
    /// `PDN_DONE` in `codec` is a condition: it holds until the power up.
    codec: u8,
    detect1: u8,
    detect2: u8,
    sense: u8,
}

impl Default for State {
    fn default() -> Self {
        let regs: BTreeMap<u16, u8> = DEFAULTS.iter().copied().collect();
        Self {
            vp_tip: regs[&TIPSENSE_CTL],
            vp_detect: regs[&MISC_DET_CTL],
            regs,
            page: 0,
            pointer: 0,
            addressed: false,
            ring: Sense::Off,
            tip: Sense::Off,
            headset: TYPE_INVALID,
            codec: 0,
            detect1: 0,
            detect2: 0,
            sense: 0,
        }
    }
}

/// The codec, with a headphone in its jack.
pub struct Cs42l83 {
    state: State,
    /// The machine's 24 MHz counter.
    counter: Arc<dyn Fn() -> u64 + Send + Sync>,
    irq: Option<Arc<dyn IrqLine>>,
    level: bool,
    id: String,
}

impl Cs42l83 {
    pub fn new(id: impl Into<String>, counter: Arc<dyn Fn() -> u64 + Send + Sync>) -> Self {
        Self {
            state: State::default(),
            counter,
            irq: None,
            level: false,
            id: id.into(),
        }
    }

    /// Wire the interrupt: high while the codec asks for service.
    pub fn set_irq(&mut self, irq: Arc<dyn IrqLine>) {
        irq.set_level(self.level);
        self.irq = Some(irq);
    }

    /// Whether an event or condition is not masked.
    pub fn interrupt(&self) -> bool {
        [
            (self.state.codec, CODEC_INT_MASK),
            (self.state.detect1, DET_INT1_MASK),
            (self.state.detect2, DET_INT2_MASK),
            (self.pll_lock(), PLL_LOCK_INT_MASK),
            (self.state.sense, TSRS_PLUG_INT_MASK),
        ]
        .into_iter()
        .any(|(status, mask)| status & !self.reg(mask) != 0)
    }

    /// The count at which a debounce ends: [`poll`](Self::poll) then.
    pub fn deadline(&self) -> Option<u64> {
        [self.state.ring, self.state.tip]
            .into_iter()
            .filter_map(|sense| match sense {
                Sense::Until(at) => Some(at),
                _ => None,
            })
            .min()
    }

    /// End each debounce whose time is over.
    pub fn poll(&mut self) {
        let now = (self.counter)();
        let before = self.sense_pairs();
        for sense in [&mut self.state.ring, &mut self.state.tip] {
            if matches!(*sense, Sense::Until(at) if now >= at) {
                *sense = Sense::Plugged;
            }
        }
        self.sense_changed(before);
        self.update_irq();
    }

    fn reg(&self, register: u16) -> u8 {
        self.state.regs.get(&register).copied().unwrap_or(0)
    }

    fn powered(&self) -> bool {
        self.reg(PWR_CTL1) & PDN_ALL == 0
    }

    /// Whether the analog tip sense runs, in either of its two modes.
    fn tip_sensed(&self) -> bool {
        self.state.vp_tip >> 6 & 1 != 0
    }

    /// The pairs of 0x1115 and 0x130f.
    fn sense_pairs(&self) -> u8 {
        [
            (self.state.ring, RSENSE_CTL3, RING_PLUGGED),
            (self.state.tip, TSENSE_CTL, TIP_PLUGGED),
        ]
        .into_iter()
        .filter(|(sense, control, _)| {
            *sense == Sense::Plugged && self.reg(*control) & SENSE_INV != 0
        })
        .fold(0, |pairs, (_, _, pair)| pairs | pair)
    }

    /// A pair that comes up is an event.
    fn sense_changed(&mut self, before: u8) {
        self.state.sense |= self.sense_pairs() & !before;
    }

    fn pll_lock(&self) -> u8 {
        self.reg(PLL_CTL1) & 1
    }

    /// 0x1b78: the microphone contact is on ground, seen while the bias is
    /// on (`HSBIAS_CTRL` 2 or 3).
    fn detect_level(&self) -> u8 {
        let setting = self.state.vp_detect;
        if setting >> 1 & 3 < 2 {
            return 0;
        }
        let level = if setting & PDN_MIC_LVL_DET == 0 {
            HS_TRUE
        } else {
            0
        };
        let short = if setting >> 3 & 3 == 3 { SHORT_TRUE } else { 0 };
        level | short
    }

    /// Whether bit 7 of 0x1b74 is set with the short detector running.
    fn measures_contact(&self) -> bool {
        self.state.vp_detect & CONTACT_START != 0 && self.detect_level() & SHORT_TRUE != 0
    }

    fn update_irq(&mut self) {
        let level = self.interrupt();
        if level != self.level {
            self.level = level;
            if let Some(irq) = &self.irq {
                irq.set_level(level);
            }
        }
    }

    /// Start or stop a debounce after its circuit's settings changed.
    fn update_sense(&mut self) {
        let now = (self.counter)();
        let next = |on: bool, control: u8, sense: Sense| match sense {
            _ if !on => Sense::Off,
            Sense::Off => Sense::Until(now + DEBOUNCE_MS[usize::from(control & 7)] * TICKS_PER_MS),
            other => other,
        };
        let powered = self.powered();
        let ring = powered && self.reg(PWR_CTL3) & RING_SENSE_PDNB != 0;
        let tip = powered && self.tip_sensed();
        self.state.ring = next(ring, self.reg(RSENSE_CTL3), self.state.ring);
        self.state.tip = next(tip, self.reg(TSENSE_CTL), self.state.tip);
    }

    fn read_register(&mut self, register: u16) -> u8 {
        match register {
            MCLK_STATUS => self.reg(MCLK_CTL) & INTERNAL_FS,
            OSC_SWITCH_STATUS => 0b100 | if self.reg(OSC_SWITCH) & 1 != 0 { 2 } else { 1 },
            TRSENSE_STATUS => self.sense_pairs(),
            HS_DET_STATUS => self.state.headset,
            CODEC_STATUS => {
                let status = self.state.codec;
                self.state.codec &= PDN_DONE;
                status
            }
            DET_INT_STATUS1 | VP_INT_STATUS1 => std::mem::take(&mut self.state.detect1),
            DET_INT_STATUS2 | VP_INT_STATUS2 => std::mem::take(&mut self.state.detect2),
            PLL_LOCK_STATUS => self.pll_lock(),
            TSRS_PLUG_STATUS => {
                self.state.sense = 0;
                self.sense_pairs()
            }
            LOAD_DET_RCSTAT | LOAD_DET_DONE => self.reg(LOAD_DET_EN) & 1,
            DET_STATUS1 if self.tip_sensed() => TIP_SENSE,
            DET_STATUS1 => 0,
            DET_STATUS2 => self.detect_level(),
            _ => self.reg(register),
        }
    }

    fn write_register(&mut self, register: u16, value: u8) {
        if read_only(register) {
            return;
        }
        if register == SOFT_RESET {
            if value & SFT_RST_REBOOT != 0 {
                self.state = State::default();
            }
            return;
        }
        let pairs = self.sense_pairs();
        let was = self.state.regs.insert(register, value).unwrap_or(0);
        match register {
            PWR_CTL1 if was & PDN_ALL == 0 && value & PDN_ALL != 0 => {
                self.state.codec = PDN_DONE;
                self.state.sense = 0;
                // The events of the detect block outlive a power down while
                // a detection mode is set (DS 4.18).
                if self.state.vp_detect >> 3 & 3 == 0 {
                    self.state.detect1 = 0;
                    self.state.detect2 = 0;
                }
            }
            PWR_CTL1 if value & PDN_ALL == 0 => self.state.codec &= !PDN_DONE,
            HSDET_CTL2 if value >> 6 == 3 && was >> 6 != 3 => {
                self.state.headset = TYPE_HEADPHONE;
                self.state.codec |= HSDET_AUTO_DONE;
            }
            _ => {}
        }
        if self.reg(MIC_DET_CTL1) & LATCH_TO_VP != 0 {
            let (tip, level) = (self.tip_sensed(), self.detect_level());
            let started = self.measures_contact();
            self.state.vp_tip = self.reg(TIPSENSE_CTL);
            self.state.vp_detect = self.reg(MISC_DET_CTL);
            match (tip, self.tip_sensed()) {
                (false, true) => self.state.detect1 |= TIP_SENSE_PLUG,
                (true, false) => self.state.detect1 &= !TIP_SENSE_PLUG,
                _ => {}
            }
            if self.measures_contact() && !started {
                self.state.detect2 |= CONTACT_DONE;
            }
            let new = self.detect_level() & !level;
            if new & SHORT_TRUE != 0 {
                self.state.detect2 |= SHORT_DETECTED;
            }
            if new & HS_TRUE != 0 {
                self.state.detect2 |= DETECT_FALSE_TRUE;
            }
        }
        self.update_sense();
        self.sense_changed(pairs);
    }

    fn register(&self) -> u16 {
        u16::from(self.state.page) << 8 | u16::from(self.state.pointer & 0x7f)
    }

    fn advance(&mut self) {
        let pointer = self.state.pointer;
        if pointer & 0x80 != 0 {
            self.state.pointer = 0x80 | (pointer.wrapping_add(1) & 0x7f);
        }
    }
}

/// The numbers of the chip and the status registers.
fn read_only(register: u16) -> bool {
    matches!(
        register,
        0x1001..=0x1005
            | MCLK_STATUS
            | OSC_SWITCH_STATUS
            | TRSENSE_STATUS
            | HS_DET_STATUS
            | 0x1301..=0x130f
            | LOAD_DET_RCSTAT
            | LOAD_DET_DONE
            | DET_STATUS1
            | DET_STATUS2
            | VP_INT_STATUS1
            | VP_INT_STATUS2
            | 0x3014
    )
}

impl I2cTarget for Cs42l83 {
    fn start(&mut self, read: bool) -> bool {
        self.state.addressed = !read;
        true
    }

    fn write(&mut self, byte: u8) {
        self.poll();
        if std::mem::take(&mut self.state.addressed) {
            self.state.pointer = byte;
            return;
        }
        if self.state.pointer & 0x7f == 0 {
            self.state.page = byte;
        } else {
            self.write_register(self.register(), byte);
        }
        self.advance();
        self.poll();
    }

    fn read(&mut self) -> u8 {
        self.poll();
        let value = if self.state.pointer & 0x7f == 0 {
            self.state.page
        } else {
            self.read_register(self.register())
        };
        self.advance();
        self.update_irq();
        value
    }

    fn stop(&mut self) {
        self.state.addressed = false;
    }
}

impl Resettable for Cs42l83 {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.state = State::default();
        self.update_irq();
        Ok(())
    }
}

/// The registers, the pointer, the debounces and the events.
impl Snapshot for Cs42l83 {
    fn state_id(&self) -> String {
        self.id.clone()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        super::save_json(&self.id, &self.state)
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        self.state = super::load_json(&self.id, state)?;
        self.level = self.interrupt();
        if let Some(irq) = &self.irq {
            irq.set_level(self.level);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
