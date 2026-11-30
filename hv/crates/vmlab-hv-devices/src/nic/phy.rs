//! The Gigabit PHY that the Raspberry Pi NICs of phase raspi have on
//! their MDIO bus: the GENET of the BCM2711 (card RC6) and RP1's Cadence
//! GEM (card RC16). A clause 22 PHY whose link follows the connection to
//! the switch and whose negotiation completes at once, at 1000 Mb/s full
//! duplex. Its identifier matches no PHY driver of Linux, so the guest binds
//! its generic PHY driver: the boards' BCM54213PE has vendor registers that
//! a guest needs only for its delays and its LEDs.
//!
//! Sources read: IEEE 802.3 clause 22 for the registers.

use serde::{Deserialize, Serialize};

/// The PHY's identifier (registers 2 and 3): no Linux PHY driver claims it.
pub(crate) const PHY_ID: [u16; 2] = [0x766d, 0x6c01];

/// The clause 22 registers of the PHY.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Phy {
    pub(crate) regs: Vec<u16>,
}

const BMCR: usize = 0;
const BMSR: usize = 1;
const ANLPAR: usize = 5;
const ANER: usize = 6;
const GBSR: usize = 10;
const BMCR_RESET: u16 = 1 << 15;
const BMCR_POWER_DOWN: u16 = 1 << 11;
const BMCR_ISOLATE: u16 = 1 << 10;
const BMCR_RESTART_AN: u16 = 1 << 9;
/// 10 and 100 Mb/s in both duplexes, extended status, preamble
/// suppression, negotiation, extended registers.
const BMSR_FIXED: u16 = 0x7949;
pub(crate) const BMSR_LINK: u16 = 1 << 2;
pub(crate) const BMSR_AN_COMPLETE: u16 = 1 << 5;
/// The partner: 10 and 100 Mb/s in both duplexes, acknowledged.
const ANLPAR_PARTNER: u16 = 0x41e1;
/// The partner: 1000 Mb/s in both duplexes; both receivers good.
const GBSR_PARTNER: u16 = 0x3c00;

impl Phy {
    pub(crate) fn new() -> Self {
        let mut regs = vec![0u16; 32];
        // Negotiation on, full duplex, 1000 Mb/s.
        regs[BMCR] = 0x1140;
        regs[2] = PHY_ID[0];
        regs[3] = PHY_ID[1];
        // We advertise 10 and 100 Mb/s in both duplexes, and 1000 full and
        // half; we can do 1000BASE-T in both duplexes.
        regs[4] = 0x01e1;
        regs[9] = 0x0300;
        regs[15] = 0x3000;
        Self { regs }
    }

    pub(crate) fn link(&self, carrier: bool) -> bool {
        carrier && self.regs[BMCR] & (BMCR_POWER_DOWN | BMCR_ISOLATE) == 0
    }

    pub(crate) fn read(&self, reg: usize, carrier: bool) -> u16 {
        let up = self.link(carrier);
        match reg {
            BMSR if up => BMSR_FIXED | BMSR_LINK | BMSR_AN_COMPLETE,
            BMSR => BMSR_FIXED,
            ANLPAR if up => ANLPAR_PARTNER,
            ANER if up => 0x0001,
            GBSR if up => GBSR_PARTNER,
            ANLPAR | ANER | GBSR => 0,
            2 | 3 | 15 => self.regs[reg],
            _ => self.regs[reg & 31],
        }
    }

    pub(crate) fn write(&mut self, reg: usize, value: u16) {
        match reg {
            BMCR if value & BMCR_RESET != 0 => *self = Self::new(),
            // A restarted negotiation completes at once.
            BMCR => self.regs[BMCR] = value & !BMCR_RESTART_AN,
            BMSR | 2 | 3 | ANLPAR | ANER | GBSR | 15 => {}
            _ => self.regs[reg & 31] = value,
        }
    }
}
