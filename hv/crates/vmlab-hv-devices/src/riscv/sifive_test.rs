//! The SiFive test device of the riscv64 `virt` machine (DESIGN.md V2d):
//! the register through which the guest powers the machine off, resets it,
//! or ends it with a failure code. OpenSBI's system reset and the kernel's
//! `poweroff` and `reboot` reach the machine here.
//!
//! Sources (L12): no text of the device was read. The register is pinned
//! by probes of QEMU 11.1.3 (L10, `docs/hwref/riscv-virt-devices-oracle.json`,
//! run `test`): a write of 2 or 4 bytes at offset 0 whose low 16 bits are
//! 0x5555 powers the machine off, 0x7777 resets it, and 0x3333 ends it with
//! the code in the high 16 bits. Every other write does nothing, and every
//! read is zero.
//!
//! The device asks; the machine does. Its owner takes the request with
//! [`SifiveTest::take_action`] after an access.

use crate::{BusDevice, DeviceError, Resettable};

/// The size of the register block in the device tree.
pub const SIZE: u64 = 0x1000;

const FAIL: u32 = 0x3333;
const PASS: u32 = 0x5555;
const RESET: u32 = 0x7777;

/// What the guest asked of the machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    PowerOff,
    Reset,
    /// The machine ends with this code.
    Fail(u16),
}

#[derive(Default)]
pub struct SifiveTest {
    action: Option<Action>,
}

impl SifiveTest {
    pub fn new() -> Self {
        Self::default()
    }

    /// What the guest asked for since the last call.
    pub fn take_action(&mut self) -> Option<Action> {
        self.action.take()
    }
}

impl BusDevice for SifiveTest {
    fn read(&mut self, _offset: u64, data: &mut [u8]) {
        data.fill(0);
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        if offset != 0 || !matches!(data.len(), 2 | 4) {
            return;
        }
        let mut bytes = [0; 4];
        bytes[..data.len()].copy_from_slice(data);
        let value = u32::from_le_bytes(bytes);
        let action = match value & 0xffff {
            PASS => Action::PowerOff,
            RESET => Action::Reset,
            FAIL => Action::Fail((value >> 16) as u16),
            _ => return,
        };
        self.action = Some(action);
    }
}

impl Resettable for SifiveTest {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.action = None;
        Ok(())
    }
}
