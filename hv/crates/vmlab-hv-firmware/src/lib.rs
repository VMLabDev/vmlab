//! Firmware inputs of the PC machines and of aarch64 `virt`, and the fw_cfg
//! port-I/O device.

pub mod acpi;
pub mod fw_cfg;
pub mod loader;
pub mod pc;
pub mod platform;
pub mod raspi;
pub mod smbios;
pub mod virt;

pub use acpi::{PciDevice, Platform};
pub use fw_cfg::FwCfg;
pub use platform::FirmwareOptions;
