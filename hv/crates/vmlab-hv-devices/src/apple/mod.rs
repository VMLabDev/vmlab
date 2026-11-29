//! The peripherals of the Apple M1 machine (phase asahi,
//! `hv/docs/plans/phase-asahi/DESIGN.md`, S1). Card Z1 brings the serial
//! port (H3); card Z2 the AIC (H4), the power manager with its CPU start
//! block (H6), the watchdog (H7) and the register files (H8 to H10).
//!
//! Sources (DESIGN.md "Sources"): W2, m1n1 up to v1.9.9 (MIT), read for
//! what the stage after our boot stage reads and writes; W4, the Linux
//! device tree `t8103.dtsi` for the addresses and interrupt numbers. Nothing
//! of them is copied. Each file names what it follows.

pub mod aic;
pub mod pmgr;
pub mod regfile;
pub mod uart;
pub mod wdt;
