//! SD storage (phase raspi, `hv/docs/plans/phase-raspi/DESIGN.md`, RD5 and
//! the EMMC2 of RD2): an SD memory card on a disk image, and the SD host
//! controller of the SDHCI specification that drives it, and SDHOST, the
//! controller of group B1 that drives the same card (RC11).

pub mod card;
pub mod sdhci;
pub mod sdhost;

#[cfg(test)]
mod oracle;
#[cfg(test)]
mod sdhost_oracle;
#[cfg(test)]
mod sdhost_tests;
#[cfg(test)]
mod tests;
