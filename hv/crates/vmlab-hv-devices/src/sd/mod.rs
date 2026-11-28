//! SD storage (phase raspi, `hv/docs/plans/phase-raspi/DESIGN.md`, RD5 and
//! the EMMC2 of RD2): an SD memory card on a disk image, and the SD host
//! controller of the SDHCI specification that drives it. SDHOST of group
//! B1 (RC11) will drive the same card.

pub mod card;
pub mod sdhci;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod oracle;
