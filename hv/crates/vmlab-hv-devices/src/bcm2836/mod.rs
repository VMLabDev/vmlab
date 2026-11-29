//! The two interrupt controllers of group B1 of the Raspberry Pi boards
//! (phase raspi, `hv/docs/plans/phase-raspi/DESIGN.md`, RD3 and RG2): the
//! ARM-local controller of the BCM2836 family, which drives the IRQ and
//! FIQ of each core (`local.rs`), and the legacy controller of the BCM2835
//! in front of it (`armctrl.rs`). The BCM2837 of the Pi 3 keeps both; the
//! BCM2711 of group B2 has a GIC-400 in their place.
//!
//! Sources (DESIGN.md "Sources"): RS1 *from memory* (the QA7 document and
//! chapter 7 of "BCM2835 ARM Peripherals"), RS3 (the tree
//! `bcm2710-rpi-3-b.dtb`), RS6 (QEMU 11.1.3's `raspi3b` through qtest,
//! `docs/hwref/raspi3b-intc-oracle.json`, recorded by
//! `scripts/raspi3b-intc-oracle.py`). No QEMU source was read.

pub mod armctrl;
pub mod local;

#[cfg(test)]
mod oracle;

/// A register's value as the bytes of a read: a whole word, else zeros.
fn put(value: u32, data: &mut [u8]) {
    if data.len() == 4 {
        data.copy_from_slice(&value.to_le_bytes());
    } else {
        data.fill(0);
    }
}
