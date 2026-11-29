//! The peripherals of the Apple M1 machine (phase asahi,
//! `hv/docs/plans/phase-asahi/DESIGN.md`, S1). Card Z1 brings the serial
//! port (H3); the AIC, the power manager and the watchdog come with Z2.
//!
//! Sources (DESIGN.md "Sources"): W2, m1n1 up to v1.9.9 (MIT), read for
//! what the stage after our boot stage reads and writes; W4, the Linux
//! device tree `t8103.dtsi` for the addresses and interrupt numbers. Nothing
//! of them is copied. Each file names what it follows.

pub mod uart;
