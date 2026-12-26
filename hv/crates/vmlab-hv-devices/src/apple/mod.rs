//! The peripherals of the Apple M1 machine (phase asahi,
//! `hv/docs/plans/phase-asahi/DESIGN.md`, S1). Card Z1 brings the serial
//! port (H3); card Z2 the AIC (H4), the power manager with its CPU start
//! block (H6), the watchdog (H7) and the register files (H8 to H10). Card
//! Z5 gives each a snapshot: its state as JSON, in a section of its own.
//! Card Z8 brings the ASC mailbox (K2, N9) and the RTKit protocol (K3,
//! N10), with one test coprocessor behind them.
//! Card Z9 brings the DART (K1, N8).
//! Card Z11 brings SART (K4, N11) and the ANS2 NVMe controller with its
//! coprocessor (K5, the Apple front of N12) on the NVMe core of Z10.
//! Card Z13 brings the I2C controllers and the type C port controller on
//! the first of them (N16).
//! Card Z12 brings the SPMI controller with the PMIC on its bus (N14) and
//! the SMC behind its ASC (N15).
//! Card Z17 brings the scan-out of the boot framebuffer (N23).
//! Card #1529 (Z14 F3) brings the type C PHY blocks of mainline's driver.
//! Card #1555 (Z13 F3) brings the interrupts of the GPIO pin controller,
//! and the plug and unplug of the type C port controller.
//! Card GZ2 brings the GPU's `sgx` block and its firmware behind an ASC
//! (GS1-GPU.md, GP-a steps 1 to 3).
//! Card Z25 brings IOMFB, the DCP's framebuffer service, up to its modes.
//! Card Z28 brings AFK, the DCP's system and DP-AV services, and the EDID.
//! Card #1774 (macos-m1 DQ3, DK1 to DK4) brings the output side of the
//! DockChannel UART.
//! Card #2684 (macos-m1 MS1 Q1 O1) brings the lock block of the memory
//! controller that `/chosen/lock-regs` describes.
//! Card #2723 (macos-m1 MC6i, Q14 = O1) brings the SEP's block: the mailbox
//! and a boot ROM endpoint that answers one request. Card #2814 (MC12g,
//! EO2) makes it a model of the SEP's boot conversation and endpoint
//! discovery, with a table of the endpoints the open texts name.
//! Card #2784 (macos-m1 MC7b) brings the SPI controller of the NOR flash
//! and the flash, which holds the NVRAM store.
//! Card #3283 (macos-m1 sound B1) brings the audio DMA engine, which no
//! machine has yet. Card #3335 brings the second clock of its driver, which
//! no machine has either.
//!
//! Sources (DESIGN.md "Sources"): W2, m1n1 up to v1.9.9 (MIT), read for
//! what the stage after our boot stage reads and writes; W4, the Linux
//! device tree `t8103.dtsi` for the addresses and interrupt numbers. Nothing
//! of them is copied. Each file names what it follows.

pub mod admac;
pub mod admac_clock;
pub mod aes;
pub mod afk;
pub mod agx;
pub mod aic;
pub mod amcc;
pub mod ans;
pub mod asc;
pub mod atcphy;
pub mod bootfb;
pub mod cd321x;
pub mod cs42l83;
pub mod dart;
pub mod dockchannel;
pub mod i2c;
pub mod iomfb;
pub mod mailbox;
pub mod pinctrl;
pub mod pmgr;
pub mod pmic;
pub mod pmp;
pub mod regfile;
pub mod rtkit;
pub mod s2r;
pub mod sart;
pub mod sep;
pub mod smc;
pub mod spi;
pub mod spmi;
pub mod uart;
pub mod wdt;

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::DeviceError;

/// The state of a device of this machine as the bytes of its section.
fn save_json<T: Serialize>(id: &str, state: &T) -> Result<Vec<u8>, DeviceError> {
    serde_json::to_vec(state).map_err(|e| DeviceError::State(format!("{id}: {e}")))
}

/// The state of a device from the bytes of its section.
fn load_json<T: DeserializeOwned>(id: &str, bytes: &[u8]) -> Result<T, DeviceError> {
    serde_json::from_slice(bytes).map_err(|e| DeviceError::State(format!("{id}: {e}")))
}
