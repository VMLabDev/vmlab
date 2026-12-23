//! Device models for vmlab-hv.
//!
//! Devices are written against the traits re-exported here from the `seam`
//! module, and know nothing about KVM: the VMM routes guest port I/O and
//! MMIO to [`BusDevice`]s, PCI configuration to [`PciDevice`]s, and wires
//! interrupts in through [`IrqLine`] and [`MsiSink`]. Virtio devices
//! implement [`VirtioDevice`] and sit behind the virtio-pci transport. Every
//! device that holds guest-visible state implements [`Snapshot`].

mod seam;

pub mod ahci;
pub mod apple;
pub mod applesmc;
pub mod ata;
pub mod audio;
pub mod bcm2835;
pub mod bcm2836;
pub mod chipset;
pub mod display;
pub mod floppy;
pub mod ged;
pub mod gic;
pub mod gicv3;
pub mod gicv3_its;
pub mod hda;
pub mod ide;
pub mod lock_order;
pub mod nic;
pub mod nvme;
pub mod pflash;
pub mod pl011;
pub mod pl031;
pub mod riscv;
pub mod rp1;
pub mod sd;
pub mod serial;
mod serial_listener;
mod sync_errors;
pub mod tpm;
pub mod usb;
pub mod vdisplay;
pub mod vdisplay_windows;
pub mod vfio;
pub mod virtio;

#[cfg(test)]
mod qtest_oracle;
#[cfg(test)]
mod riscv_virt_oracle;
#[cfg(test)]
pub mod state_fuzzing;
// The device fuzz targets of #2638 call their bodies through this crate,
// which cargo-fuzz builds with `--cfg fuzzing`.
#[cfg(any(test, fuzzing))]
pub mod storage_fuzzing;
#[cfg(test)]
mod virt_oracle;

pub use seam::*;
