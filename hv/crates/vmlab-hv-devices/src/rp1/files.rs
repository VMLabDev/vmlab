//! The register files of tier T2 of RP1 (DESIGN.md RD4): the clocks and
//! the GPIO banks. Each keeps what is written and reads what lets its
//! driver finish its probe and set its clocks without a timeout (RU6, from
//! Linux's `clk-rp1.c` and `pinctrl-rp1.c`, RS7 under Q2):
//!
//! - The clocks (`clocks@18000`): the `CS` register of each PLL reads
//!   `LOCK` (bit 31), which `rp1_pll_core_on` waits on for 100 ms; the
//!   secondary and tertiary dividers read `IMPL` (bit 31), which
//!   `rp1_pll_divider_on` warns without; the `STATUS` of each of the eight
//!   frequency counters reads `DONE` and never `RUNNING`, which every clock
//!   that turns on waits on for 100 ms (the driver measures each rate). The
//!   primary dividers of the PLLs start at 5 and 1, as the driver logs an
//!   error at its probe for a divider of 0.
//! - The GPIO, RIO and pad banks (`gpio@d0000`): 16 KiB each, with the
//!   atomic aliases of RP1 at `+0x1000` (XOR), `+0x2000` (set) and
//!   `+0x3000` (clear). The `IN` register of a RIO bank reads the level of
//!   each pin that is an output (`OUT` and `OE`), an input reads 0 (RQ1).
//!   The status and the interrupt status of each pin read 0: no pin
//!   interrupts.

/// The `LOCK` bit of a PLL's `CS`, the `IMPL` bit of its dividers.
const PLL_CS_LOCK: u32 = 1 << 31;
const PLL_SEC_IMPL: u32 = 1 << 31;
/// The PLLs' registers, from the start of the clocks block: `CS` of each
/// PLL, their secondary dividers and the audio PLL's tertiary one, and
/// their primary dividers.
const PLL_CS: [u64; 3] = [0x8000, 0xc000, 0x1_0000];
const PLL_DIVIDERS: [u64; 4] = [0x8014, 0xc014, 0xc018, 0x1_0014];
const PLL_PRIM: [u64; 3] = [0x8010, 0xc010, 0x1_0010];
/// A primary divider of 5 then 1.
const PLL_PRIM_RESET: u32 = 5 << 16 | 1 << 12;
/// The frequency counters: eight of 0x20 bytes, `STATUS` at 0x234.
const FC_STATUS: u64 = 0x234;
const FC_SIZE: u64 = 0x20;
const FC_COUNT: u64 = 8;
const FC_STATUS_DONE: u32 = 1 << 4;

/// The words of a block that are not 0, by index.
fn sparse(registers: &[u32]) -> Vec<(u32, u32)> {
    registers
        .iter()
        .enumerate()
        .filter(|(_, value)| **value != 0)
        .map(|(index, value)| (index as u32, *value))
        .collect()
}

/// A block of zeros with the words of `saved`; `false`, and the block
/// unchanged, when an index is outside it.
fn unsparse(registers: &mut [u32], saved: &[(u32, u32)]) -> bool {
    if saved
        .iter()
        .any(|(index, _)| *index as usize >= registers.len())
    {
        return false;
    }
    registers.fill(0);
    for (index, value) in saved {
        registers[*index as usize] = *value;
    }
    true
}

/// The clocks of RP1.
pub struct Clocks {
    registers: Vec<u32>,
}

impl Clocks {
    pub fn new() -> Self {
        let mut clocks = Self {
            registers: vec![0; (super::map::CLOCKS_SIZE / 4) as usize],
        };
        clocks.reset();
        clocks
    }

    /// The registers that are not 0, by index: a snapshot (card RC17).
    pub fn saved(&self) -> Vec<(u32, u32)> {
        sparse(&self.registers)
    }

    /// Put back what [`Self::saved`] gave: `false` when an index is
    /// outside the block.
    pub fn restore(&mut self, saved: &[(u32, u32)]) -> bool {
        unsparse(&mut self.registers, saved)
    }

    pub fn reset(&mut self) {
        self.registers.fill(0);
        for prim in PLL_PRIM {
            self.registers[(prim / 4) as usize] = PLL_PRIM_RESET;
        }
    }

    pub fn read(&self, offset: u64) -> u32 {
        let value = self
            .registers
            .get((offset / 4) as usize)
            .copied()
            .unwrap_or(0);
        if PLL_CS.contains(&offset) {
            value | PLL_CS_LOCK
        } else if PLL_DIVIDERS.contains(&offset) {
            value | PLL_SEC_IMPL
        } else if (FC_STATUS..FC_STATUS + FC_SIZE * FC_COUNT).contains(&offset)
            && (offset - FC_STATUS).is_multiple_of(FC_SIZE)
        {
            FC_STATUS_DONE
        } else {
            value
        }
    }

    pub fn write(&mut self, offset: u64, value: u32) {
        if let Some(slot) = self.registers.get_mut((offset / 4) as usize) {
            *slot = value;
        }
    }
}

impl Default for Clocks {
    fn default() -> Self {
        Self::new()
    }
}

/// The size of a bank, and of the register range within it that the
/// aliases repeat.
const BANK: u64 = 0x4000;
const ALIASED: u64 = 0x1000;
/// The RIO banks start 64 KiB into the block, the pads 128 KiB.
const RIO: u64 = 0x1_0000;
const PADS: u64 = 0x2_0000;
const RIO_OUT: u64 = 0x0;
const RIO_OE: u64 = 0x4;
const RIO_IN: u64 = 0x8;
/// The interrupt status of an IO bank for the ARM (`PROC0_INTS`).
const INTS: u64 = 0x124;

/// The GPIO, RIO and pad banks of RP1.
pub struct Gpio {
    registers: Vec<u32>,
}

impl Gpio {
    pub fn new() -> Self {
        Self {
            registers: vec![0; (super::map::GPIO_SIZE / 4) as usize],
        }
    }

    /// The registers that are not 0, by index: a snapshot (card RC17).
    pub fn saved(&self) -> Vec<(u32, u32)> {
        sparse(&self.registers)
    }

    /// Put back what [`Self::saved`] gave: `false` when an index is
    /// outside the block.
    pub fn restore(&mut self, saved: &[(u32, u32)]) -> bool {
        unsparse(&mut self.registers, saved)
    }

    pub fn reset(&mut self) {
        self.registers.fill(0);
    }

    /// The register that an offset names, with its alias.
    fn decode(offset: u64) -> (u64, u64) {
        let bank = offset & !(BANK - 1);
        let alias = (offset % BANK) / ALIASED;
        (bank + offset % ALIASED, alias)
    }

    fn stored(&self, register: u64) -> u32 {
        self.registers
            .get((register / 4) as usize)
            .copied()
            .unwrap_or(0)
    }

    pub fn read(&self, offset: u64) -> u32 {
        let (register, _) = Self::decode(offset);
        let within = register % BANK;
        match register {
            // A pin's level: its output where it drives one.
            r if (RIO..PADS).contains(&r) && within == RIO_IN => {
                let bank = r - RIO_IN;
                self.stored(bank + RIO_OUT) & self.stored(bank + RIO_OE)
            }
            // The status of each pin, and the interrupt status of each
            // bank, read 0: no pin interrupts.
            r if r < RIO && (within < 0x100 && within.is_multiple_of(8) || within == INTS) => 0,
            r => self.stored(r),
        }
    }

    pub fn write(&mut self, offset: u64, value: u32) {
        let (register, alias) = Self::decode(offset);
        let Some(slot) = self.registers.get_mut((register / 4) as usize) else {
            return;
        };
        *slot = match alias {
            0 => value,
            1 => *slot ^ value,
            2 => *slot | value,
            _ => *slot & !value,
        };
    }
}

impl Default for Gpio {
    fn default() -> Self {
        Self::new()
    }
}
