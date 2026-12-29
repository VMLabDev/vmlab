//! The virtual machine: guest memory, vCPU threads on KVM or on the
//! emulator, the I/O buses, the machine models, the control server and
//! snapshot orchestration.

pub mod a20;
pub mod acpi;
pub mod apple;
pub mod audio;
mod background;
pub mod builder;
pub mod bus;
pub mod chipset;
mod clock;
mod coalesced;
pub mod control;
mod debug;
pub mod diagnostics;
mod display;
pub mod e820;
pub mod error;
pub mod factory;
mod gpu;
pub mod guest_trace;
pub mod host;
pub mod hyperv;
pub mod kvm;
mod kvm_stats;
pub mod layout;
pub mod loader;
mod macos;
pub mod memory;
pub mod pc;
pub mod pci;
pub mod pm;
pub mod q35;
pub mod raspi;
mod reset;
pub mod riscv_virt;
pub mod serial_log;
pub mod smm;
pub mod snapshot;
pub mod vcpu;
mod vdisplay;
mod vfio;
pub mod virt;
pub mod vm;

#[cfg(test)]
mod kvm_tests;
#[cfg(test)]
mod snapshot_tests;

pub use builder::{build, validate};
pub use error::{DeviceUnavailable, VmmError};
pub use factory::{DeviceFactory, NoDevices};
pub use vm::{ExitReason, Vm, VmHandle};
pub use vmlab_hv_tcg_aarch64::small::{Heap as VcpuHeap, make_reserves};
