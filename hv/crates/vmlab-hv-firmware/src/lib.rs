//! Firmware inputs of the PC machines, of aarch64 `virt` and of the Apple M1
//! boot stage (phase asahi), and the fw_cfg
//! port-I/O device.

pub mod acpi;
pub mod apple;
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
