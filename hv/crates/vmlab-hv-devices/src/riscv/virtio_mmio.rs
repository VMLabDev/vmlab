//! The eight virtio-mmio slots of the riscv64 `virt` machine, empty
//! (DESIGN.md V2f). vmlab puts its devices on PCI, so every slot is empty,
//! and the kernel's probe of each must end as it does on QEMU: it reads the
//! magic value, version 1 (legacy), device ID 0 and the vendor ID, and
//! leaves the slot.
//!
//! Sources: the probes of QEMU 11.1.3 (L10,
//! `docs/hwref/riscv-virt-devices-oracle.json`, run `virtio-mmio`). Every
//! other register reads zero and keeps nothing. An 8-byte access is two
//! 4-byte ones, and a narrower one at a 4-byte boundary reads the low bytes
//! of the register there and zero elsewhere.

use crate::BusDevice;

/// The size of one slot.
pub const SIZE: u64 = 0x200;
/// The slots, and the distance between two.
pub const SLOTS: u64 = 8;
pub const STRIDE: u64 = 0x1000;

/// "virt".
const MAGIC: u32 = 0x7472_6976;
const VERSION: u32 = 1;
/// "QEMU".
const VENDOR: u32 = 0x554d_4551;

/// One empty slot.
#[derive(Default)]
pub struct EmptySlot;

fn register(offset: u64) -> u32 {
    match offset {
        0x000 => MAGIC,
        0x004 => VERSION,
        0x00c => VENDOR,
        _ => 0,
    }
}

impl BusDevice for EmptySlot {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        data.fill(0);
        match data.len() {
            8 => {
                data[..4].copy_from_slice(&register(offset).to_le_bytes());
                data[4..].copy_from_slice(&register(offset + 4).to_le_bytes());
            }
            len @ (1 | 2 | 4) if offset.is_multiple_of(4) => {
                data.copy_from_slice(&register(offset).to_le_bytes()[..len]);
            }
            _ => {}
        }
    }

    fn write(&mut self, _offset: u64, _data: &[u8]) {}
}
