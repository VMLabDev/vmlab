//! The peripherals of the Broadcom SoCs of the Raspberry Pi boards (phase
//! raspi, `hv/docs/plans/phase-raspi/DESIGN.md`, RD1 and RD2): the system
//! timer, the VideoCore mailbox with its property channel and its
//! framebuffer (RD7), the DMA engine's memory copies, the power manager and
//! its watchdog, the aux block with the mini UART, the RNG200 of
//! the BCM2711, and the register files of tier T2.
//!
//! Sources (DESIGN.md "Sources"): RS1, the public "BCM2835 ARM
//! Peripherals" and "BCM2711 ARM Peripherals" documents, *from memory*,
//! where QEMU's answers below did not settle a register; RS3, the device
//! tree `bcm2711-rpi-4-b.dtb` of `raspberrypi/firmware` and the wiki of the
//! mailbox property interface; RS6, a running QEMU 11.1.3 `raspi4b`
//! through qtest (`docs/hwref/raspi4b-devices-oracle.json`, recorded by
//! `scripts/raspi-devices-oracle.py`); RS7, QEMU's `hw/char/bcm2835_aux.c`,
//! `hw/misc/bcm2835_mbox.c`, `hw/misc/bcm2835_powermgt.c` and
//! `hw/timer/bcm2835_systmr.c`, read to settle behaviour and not copied.
//! Each file names where it follows QEMU and where the documents.

pub mod aux;
pub mod dma;
pub mod framebuffer;
pub mod mailbox;
pub mod mphi;
pub mod pm;
pub mod property;
pub mod regfile;
pub mod rng;
pub mod rng200;
pub mod systimer;

#[cfg(test)]
mod oracle;

/// The value of a 32-bit register as the bytes of an access of any width
/// at `offset`: a narrower access reads the bytes of the register that it
/// covers.
pub(crate) fn put(offset: u64, value: u32, data: &mut [u8]) {
    let bytes = value.to_le_bytes();
    let start = (offset & 3) as usize;
    for (index, byte) in data.iter_mut().enumerate() {
        *byte = bytes.get(start + index).copied().unwrap_or(0);
    }
}

/// The 32-bit value of a write of any width. A narrower write puts its
/// bytes at their place and zero elsewhere.
pub(crate) fn take(offset: u64, data: &[u8]) -> u32 {
    let mut bytes = [0u8; 4];
    let start = (offset & 3) as usize;
    for (index, byte) in data.iter().enumerate() {
        if let Some(slot) = bytes.get_mut(start + index) {
            *slot = *byte;
        }
    }
    u32::from_le_bytes(bytes)
}

/// The password that the power manager and the clock manager want in the
/// top byte of every write.
pub const PASSWORD: u32 = 0x5a00_0000;

/// The largest snapshot section of a device of this family.
const MAX_STATE: usize = 256 << 10;

/// A snapshot section (RG7 of phase raspi, card RC7): a magic of eight
/// bytes that names the device and the version of its layout, then JSON.
pub(crate) fn save_state<T: serde::Serialize>(
    magic: &[u8; 8],
    state: &T,
) -> Result<Vec<u8>, crate::DeviceError> {
    let mut bytes = magic.to_vec();
    serde_json::to_writer(&mut bytes, state)
        .map_err(|e| crate::DeviceError::State(e.to_string()))?;
    Ok(bytes)
}

/// Read a section that [`save_state`] wrote with `magic`.
pub(crate) fn load_state<T: serde::de::DeserializeOwned>(
    magic: &[u8; 8],
    bytes: &[u8],
    what: &str,
) -> Result<T, crate::DeviceError> {
    let invalid = |why: String| crate::DeviceError::State(format!("{what}: {why}"));
    if bytes.len() > MAX_STATE {
        return Err(invalid("the state is too large".into()));
    }
    let body = bytes
        .strip_prefix(magic.as_slice())
        .ok_or_else(|| invalid("another device or version".into()))?;
    serde_json::from_slice(body).map_err(|e| invalid(e.to_string()))
}

#[cfg(test)]
mod snapshot_tests;
