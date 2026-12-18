//! The root port of a PCIe host of a type C port of the Apple M1 with
//! nothing behind it (phase macos-m1, card #2768, MC6w): `apciec0` and
//! `apciec1` of the ADT (`apciec,t8103`), the hosts that carry PCIe
//! tunnelled over Thunderbolt. The machine has no Thunderbolt: each host
//! is one root port whose link never comes up.
//!
//! Why it is here: the 13.5 kernel of macOS starts a driver for each of
//! the two nodes, writes the port's register block, reads the root port's
//! configuration space through the ECAM and panics when that has no PCI
//! Express capability ("_expressCapOffset != 0", a trace; mark TR). With
//! no device at the ECAM the status word read 0: no capability list.
//!
//! Sources, read for facts, nothing copied:
//!
//! - **Read on the J293** (the tree and the registry of a MacBookPro17,1
//!   under macOS, as a user): the `reg` of the two nodes (the ECAM first,
//!   then three blocks, the port's register block third), and of the root
//!   port as macOS shows it: vendor 0x106b, device 0x1010, revision 0, a
//!   PCI-to-PCI bridge, the capabilities at 0x40 (power management), 0x50
//!   (MSI), 0x70 (PCI Express) and 0x100 (advanced error reporting), the
//!   PCI Express capabilities word 0x42, the device capabilities 0x8000,
//!   the link capabilities 0x73_3901, the root capabilities 1, the device
//!   capabilities 2 0xc1f and the link capabilities 2 2. The J293 also has
//!   a precision time capability and a vendor capability after 0x100,
//!   which the model does not have (mark D: the kernel has not asked).
//! - The PCI Express base specification, for the type 1 header and the
//!   layout of each capability.
//!
//! What the model does:
//!
//! - The ECAM (256 MiB, the node's first `reg`): bus 0, device 0, function
//!   0 is the root port. Every other address reads all ones, as a bus with
//!   no function does.
//! - The root port's configuration space: the identity and the capability
//!   chain above. The command, the bus numbers, the windows, the bridge
//!   control, the control words of each capability and the mask and
//!   severity words of the error reporting keep what is written. Every
//!   status word reads 0: the link is down (no data link, no training),
//!   no error and no event is ever recorded, and a write of 1 to clear
//!   one changes nothing.
//! - The port's register block (32 KiB, the node's third `reg`): each word
//!   keeps what is written (mark D: no text describes the block; the
//!   kernel writes about 90 words and reads back three), but the word at
//!   0x100, which reads 0 (mark D: by the place of `PORT_INTSTAT` in
//!   Linux's `pcie-apple.c` for the sibling host `apcie`, the events of
//!   the port, written to clear; an idle port has none). The port raises
//!   no interrupt.
//! - The node's two other blocks have no model: the kernel does not
//!   access them before the port's link is up.

use std::collections::BTreeMap;
use std::sync::Arc;

use parking_lot::Mutex;
use vmlab_hv_devices::{BusDevice, DeviceError, Resettable, Snapshot};

/// The size of the ECAM (the first `reg` of the node, read on the J293).
pub const ECAM_SIZE: u64 = 0x1000_0000;
/// The size of the port's register block (the third `reg`).
pub const PORT_SIZE: u64 = 0x8000;

/// The root port's identity (read on the J293): 106b:1010.
pub const ROOT_PORT_ID: u32 = 0x1010_106b;
/// The capabilities of the root port (read on the J293).
pub const PM_CAP: usize = 0x40;
pub const MSI_CAP: usize = 0x50;
pub const PCIE_CAP: usize = 0x70;
pub const AER_CAP: usize = 0x100;
/// The link capabilities (read on the J293).
pub const LINK_CAPABILITIES: u32 = 0x0073_3901;
/// The device capabilities 2 (read on the J293).
pub const DEVICE_CAPABILITIES_2: u32 = 0xc1f;
/// The port's word of events, which reads 0.
pub const PORT_EVENTS: usize = 0x100;

/// The root port of one host, with its register block.
pub struct IdleRootPort {
    name: String,
    regs: BTreeMap<usize, u32>,
    config: BTreeMap<usize, u32>,
}

impl IdleRootPort {
    /// The port of the host `name` (`apciec0`), which names it in a
    /// snapshot.
    pub fn new(name: &str) -> Self {
        Self {
            name: format!("apple/{name}"),
            regs: BTreeMap::new(),
            config: BTreeMap::new(),
        }
    }

    fn stored(&self, offset: usize) -> u32 {
        self.config.get(&offset).copied().unwrap_or(0)
    }

    /// A dword of the root port's configuration space.
    pub fn config_read(&self, offset: usize) -> u32 {
        let stored = self.stored(offset);
        let pcie = PCIE_CAP;
        match offset {
            0x00 => ROOT_PORT_ID,
            // Status: a capability list.
            0x04 => stored | 0x0010_0000,
            // A PCI-to-PCI bridge, revision 0.
            0x08 => 0x0604_0000,
            // A type 1 header.
            0x0c => 0x0001_0000 | stored,
            // A 64-bit prefetchable window.
            0x24 => stored | 0x0001_0001,
            0x34 => PM_CAP as u32,
            // Power management, version 3.
            o if o == PM_CAP => 0x0003_0001 | (MSI_CAP as u32) << 8,
            // MSI, with a 64-bit address.
            o if o == MSI_CAP => stored | 0x0080_0005 | (PCIE_CAP as u32) << 8,
            // PCI Express version 2, a root port.
            o if o == pcie => 0x0042_0010,
            o if o == pcie + 0x04 => 0x0000_8000,
            o if o == pcie + 0x0c => LINK_CAPABILITIES,
            // The root capabilities in the high half.
            o if o == pcie + 0x1c => stored | 0x0001_0000,
            o if o == pcie + 0x24 => DEVICE_CAPABILITIES_2,
            o if o == pcie + 0x2c => 0x2,
            // Advanced error reporting, version 2, the last capability.
            o if o == AER_CAP => 0x0002_0001,
            _ => stored,
        }
    }

    /// The bits of a configuration dword that keep what is written. A
    /// status half is not among them.
    fn config_writable(offset: usize) -> u32 {
        let pcie = PCIE_CAP;
        match offset {
            0x04 => 0x0000_0547,
            0x0c => 0x0000_ffff,
            0x18 => 0x00ff_ffff,
            0x20 | 0x24 => 0xfff0_fff0,
            0x28 | 0x2c => 0xffff_ffff,
            0x3c => 0x00ff_00ff,
            o if o == PM_CAP + 4 => 0x0000_0103,
            // The enable and the count of messages.
            o if o == MSI_CAP => 0x0071_0000,
            o if o == MSI_CAP + 4 || o == MSI_CAP + 8 => 0xffff_ffff,
            o if o == MSI_CAP + 0xc => 0x0000_ffff,
            // The control halves of the device, the link, the slot, the
            // root, and of their second words.
            o if o == pcie + 0x08
                || o == pcie + 0x10
                || o == pcie + 0x18
                || o == pcie + 0x1c
                || o == pcie + 0x28
                || o == pcie + 0x30 =>
            {
                0x0000_ffff
            }
            // The masks and the severity of the error reporting, its
            // control bits, and the root's error command.
            o if o == AER_CAP + 0x08 || o == AER_CAP + 0x0c || o == AER_CAP + 0x14 => 0xffff_ffff,
            o if o == AER_CAP + 0x18 => 0x0000_0140,
            o if o == AER_CAP + 0x2c => 0x0000_0007,
            _ => 0,
        }
    }

    pub fn config_write(&mut self, offset: usize, value: u32, mask: u32) {
        let keep = Self::config_writable(offset) & mask;
        let word = (self.stored(offset) & !keep) | (value & keep);
        if word == 0 {
            self.config.remove(&offset);
        } else {
            self.config.insert(offset, word);
        }
    }

    fn port_read(&self, offset: usize) -> u32 {
        match offset {
            PORT_EVENTS => 0,
            _ => self.regs.get(&offset).copied().unwrap_or(0),
        }
    }

    fn port_write(&mut self, offset: usize, value: u32) {
        if value == 0 || offset == PORT_EVENTS {
            self.regs.remove(&offset);
        } else {
            self.regs.insert(offset, value);
        }
    }
}

/// The host's blocks on the bus.
#[derive(Clone, Copy)]
pub enum Block {
    Ecam,
    Port,
}

/// One block of the host, as a bus device.
pub struct Region {
    pub host: Arc<Mutex<IdleRootPort>>,
    pub block: Block,
}

fn dword_mask(within: usize, len: usize) -> u32 {
    (0..len).fold(0, |m, i| m | 0xff << ((within + i) * 8))
}

impl BusDevice for Region {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let within = (offset & 3) as usize;
        let aligned = (offset & !3) as usize;
        if within + data.len() > 4 {
            data.fill(0xff);
            return;
        }
        let host = self.host.lock();
        let value = match self.block {
            Block::Port => host.port_read(aligned),
            // Bus 0, device 0, function 0: the first 4 KiB.
            Block::Ecam if aligned < 0x1000 => host.config_read(aligned),
            Block::Ecam => u32::MAX,
        };
        log::trace!("{}: read {aligned:#x} {value:#x}", host.name);
        data.copy_from_slice(&value.to_le_bytes()[within..within + data.len()]);
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        let within = (offset & 3) as usize;
        let aligned = (offset & !3) as usize;
        if within + data.len() > 4 {
            return;
        }
        let mut bytes = [0u8; 4];
        bytes[within..within + data.len()].copy_from_slice(data);
        let value = u32::from_le_bytes(bytes);
        let mask = dword_mask(within, data.len());
        let mut host = self.host.lock();
        log::trace!("{}: write {aligned:#x} {value:#x}", host.name);
        match self.block {
            Block::Port => {
                let old = host.port_read(aligned);
                host.port_write(aligned, (old & !mask) | (value & mask));
            }
            Block::Ecam if aligned < 0x1000 => host.config_write(aligned, value, mask),
            Block::Ecam => {}
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Saved {
    regs: Vec<(usize, u32)>,
    config: Vec<(usize, u32)>,
}

/// The words that the guest wrote: the port's block and the configuration
/// space.
impl Snapshot for IdleRootPort {
    fn state_id(&self) -> String {
        self.name.clone()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        serde_json::to_vec(&Saved {
            regs: self.regs.iter().map(|(k, v)| (*k, *v)).collect(),
            config: self.config.iter().map(|(k, v)| (*k, *v)).collect(),
        })
        .map_err(|e| DeviceError::State(e.to_string()))
    }

    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceError> {
        let invalid = |why: &str| DeviceError::State(format!("{}: {why}", self.name));
        if bytes.len() > 1 << 20 {
            return Err(invalid("the state is too large"));
        }
        let saved: Saved = serde_json::from_slice(bytes).map_err(|e| invalid(&e.to_string()))?;
        if saved
            .regs
            .iter()
            .any(|(k, _)| *k as u64 >= PORT_SIZE || k % 4 != 0)
            || saved.config.iter().any(|(k, _)| *k >= 0x1000 || k % 4 != 0)
        {
            return Err(invalid("the state has another shape"));
        }
        self.regs = saved.regs.into_iter().collect();
        self.config = saved.config.into_iter().collect();
        Ok(())
    }
}

impl Resettable for IdleRootPort {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.regs.clear();
        self.config.clear();
        Ok(())
    }
}

#[cfg(test)]
mod tests;
