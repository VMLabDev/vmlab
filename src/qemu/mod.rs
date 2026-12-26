//! What a machine launch is made of, whichever module once named it after
//! QEMU: hardware resolution, launch inputs, firmware lookup, host GPUs and
//! process management (PRD §3, §5.2). QEMU runs no machine (phase 3d C16).

pub mod baseline_jpeg;
pub mod bootsplash;
pub mod cmdline;
pub mod container;
pub mod firmware;
pub mod gpu_ram;
pub mod hostgpu;
pub mod keepawake;
pub mod process;
pub mod resolve;
pub mod tsc;
pub mod virtiofsd;
pub mod vk_layer;

pub use cmdline::{
    Accel, HypervisorShare, NicBackend, NicSpec, VmPaths, host_apic_virtualization,
    host_nested_problem, hyperv_not_applied, kvm_available, qemu_arch,
    secure_boot_store_unprotected, tsc_not_applied,
};
pub use process::Proc;
pub use resolve::{ResolvedContainer, ResolvedVm, resolve_container, resolve_vm};
