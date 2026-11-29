//! The devices of the riscv64 `virt` machine that no other machine has
//! (phase 3b, DESIGN.md V2, card C6): the SiFive PLIC, the CLINT, the
//! goldfish RTC, the SiFive test device, the 16550 over MMIO and the empty
//! virtio-mmio slots.
//!
//! Each register map and each answer is pinned by what a running QEMU
//! 11.1.3 does (L10), recorded through qtest by
//! `scripts/riscv-virt-devices-oracle.py` into
//! `docs/hwref/riscv-virt-devices-oracle.json`, and replayed on these
//! models by the tests of `riscv_virt_oracle`. The documents read are named
//! in the header of each model. No QEMU source was read.
//!
//! Most of these devices take 4-byte accesses. On QEMU an 8-byte access to
//! one of them is two 4-byte accesses, the lower address first, and a
//! narrower one reads zero and writes nothing ([`word_read`],
//! [`word_write`]).

pub mod clint;
pub mod goldfish_rtc;
pub mod plic;
pub mod sifive_test;
pub mod uart;
pub mod virtio_mmio;

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::DeviceError;

/// The most bytes of the saved state of one of these devices.
const STATE_LIMIT: usize = 64 * 1024;

/// The saved state of a device (card C9): `magic`, its layout and version,
/// then `state` as JSON.
pub(crate) fn save_json<T: Serialize>(magic: &[u8], state: &T) -> Result<Vec<u8>, DeviceError> {
    let mut bytes = magic.to_vec();
    serde_json::to_writer(&mut bytes, state).map_err(|e| DeviceError::State(e.to_string()))?;
    Ok(bytes)
}

/// The state that [`save_json`] wrote with `magic`. `id` names the device
/// in an error.
pub(crate) fn restore_json<T: DeserializeOwned>(
    id: &str,
    magic: &[u8],
    bytes: &[u8],
) -> Result<T, DeviceError> {
    let body = bytes
        .strip_prefix(magic)
        .filter(|_| bytes.len() <= STATE_LIMIT)
        .ok_or_else(|| DeviceError::State(format!("{id}: invalid state or version")))?;
    serde_json::from_slice(body).map_err(|e| DeviceError::State(format!("{id}: {e}")))
}

/// Read `data` from registers of 4 bytes: one, or two for 8 bytes.
pub(crate) fn word_read(offset: u64, data: &mut [u8], mut read: impl FnMut(u64) -> u32) {
    data.fill(0);
    match data.len() {
        4 => data.copy_from_slice(&read(offset).to_le_bytes()),
        8 => {
            let low = read(offset);
            let high = read(offset.wrapping_add(4));
            data[..4].copy_from_slice(&low.to_le_bytes());
            data[4..].copy_from_slice(&high.to_le_bytes());
        }
        _ => {}
    }
}

/// Write `data` to registers of 4 bytes: one, or two for 8 bytes.
pub(crate) fn word_write(offset: u64, data: &[u8], mut write: impl FnMut(u64, u32)) {
    let word = |bytes: &[u8]| u32::from_le_bytes(bytes.try_into().expect("four bytes"));
    match data.len() {
        4 => write(offset, word(data)),
        8 => {
            write(offset, word(&data[..4]));
            write(offset.wrapping_add(4), word(&data[4..]));
        }
        _ => {}
    }
}

/// Write `value` to a 64-bit register as the 32-bit half at `offset`
/// (bit 2 picks the half).
pub(crate) fn set_half(register: u64, offset: u64, value: u32) -> u64 {
    if offset & 4 == 0 {
        (register & !0xffff_ffff) | u64::from(value)
    } else {
        (register & 0xffff_ffff) | u64::from(value) << 32
    }
}

/// The 32-bit half of a 64-bit register at `offset`.
pub(crate) fn half(register: u64, offset: u64) -> u32 {
    (register >> (8 * (offset & 4))) as u32
}
