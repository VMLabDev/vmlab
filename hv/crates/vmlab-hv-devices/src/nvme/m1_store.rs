//! Namespaces 2 and 3 of the Apple M1's ANS2 (phase macos-m1, card #3104,
//! stop G660).
//!
//! Why: a real M1 has two small namespaces beside its disk. The registry
//! of macOS on a J293 names them (class and property names only, `ioreg`):
//! 2 is the one of the panic log, 3 is one that the registry calls EAN. At
//! each start the program of macOS that collects the logs of a panic asks
//! for the service of namespace 2 and waits for it. Without the service it
//! ends itself with a trap 120 seconds later, again and again.
//!
//! The sizes are those of `nvme0n2` and `nvme0n3` under Linux on the M1:
//! 3 MiB and 128 MiB, whatever the size of the disk (public listings of
//! `lsblk` on Mac minis and MacBooks, among them issue 181 of
//! AsahiLinux/asahi-installer).
//!
//! What Apple's driver takes from vendor areas, measured on this model
//! (mark TR, card #3104):
//!
//! - [`TYPE`] of identify namespace is the namespace's type, by the line
//!   that the driver prints for each. The types that it wants are in the
//!   property `namespaces` of the tree's `/arm-io/ans`, three numbers of 4
//!   bytes for each namespace: the first is its number, the second the
//!   type. So they come from the user's tree, and are 0 without one.
//! - [`NAND_GB`] of identify controller is the capacity of the flash in
//!   units of 10^9 bytes, by the registry of the guest. With 0 the driver
//!   publishes namespace 1 only.
//!
//! Both places may be a part of a wider field.
//!
//! Ours (mark D): the content is zeros at first. It is in the memory of
//! the machine, as its NOR flash is: a reset keeps it, so that the start
//! after a panic finds what the kernel wrote, and a snapshot has it. It is
//! gone when vmlab-hv ends.

use std::collections::BTreeMap;

use super::{le32, status};

/// The number of the panic log.
pub const PANIC_LOG: u32 = 2;
/// The number of the other one.
pub const EAN: u32 = 3;
/// The size of a block, that of namespace 1 on the M1.
pub const BLOCK: usize = 4096;

/// Where identify namespace has the type, 4 bytes.
pub const TYPE: usize = 384;
/// Where identify controller has the capacity of the flash, 2 bytes.
pub const NAND_GB: usize = 3590;

/// How many blocks namespace `nsid` has, if it is one of the two.
pub fn blocks(nsid: u32) -> Option<u64> {
    match nsid {
        PANIC_LOG => Some((3 << 20) / BLOCK as u64),
        EAN => Some((128 << 20) / BLOCK as u64),
        _ => None,
    }
}

/// The blocks that the guest wrote, by namespace and number. The others
/// are zeros.
#[derive(Default)]
pub struct M1Store(BTreeMap<(u32, u32), Box<[u8]>>);

impl M1Store {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The numbers of `count` blocks of `nsid` from `slba` on.
    fn range(nsid: u32, slba: u64, count: u64) -> Result<std::ops::Range<u32>, u16> {
        let blocks = blocks(nsid).ok_or(status::INVALID_NAMESPACE)?;
        match slba.checked_add(count) {
            Some(end) if end <= blocks => Ok(slba as u32..end as u32),
            _ => Err(status::LBA_RANGE),
        }
    }

    pub fn read(&self, nsid: u32, slba: u64, count: u64) -> Result<Vec<u8>, u16> {
        let range = Self::range(nsid, slba, count)?;
        let mut data = vec![0; range.len() * BLOCK];
        for (&(_, block), content) in self.0.range((nsid, range.start)..(nsid, range.end)) {
            let at = (block - range.start) as usize * BLOCK;
            data[at..at + BLOCK].copy_from_slice(content);
        }
        Ok(data)
    }

    /// Write whole blocks from `slba` on.
    pub fn write(&mut self, nsid: u32, slba: u64, data: &[u8]) -> Result<(), u16> {
        let range = Self::range(nsid, slba, (data.len() / BLOCK) as u64)?;
        for (block, content) in range.zip(data.as_chunks::<BLOCK>().0) {
            self.0.insert((nsid, block), content[..].into());
        }
        Ok(())
    }

    pub fn zero(&mut self, nsid: u32, slba: u64, count: u64) -> Result<(), u16> {
        for block in Self::range(nsid, slba, count)? {
            self.0.remove(&(nsid, block));
        }
        Ok(())
    }

    /// The blocks that were written, each after its namespace and number:
    /// nothing when nobody wrote.
    pub fn save(&self) -> Vec<u8> {
        let mut state = Vec::new();
        self.save_into(&mut state);
        state
    }

    pub(crate) fn save_into(&self, state: &mut Vec<u8>) {
        state.reserve(self.0.len() * (8 + BLOCK));
        for ((nsid, block), content) in &self.0 {
            state.extend(nsid.to_le_bytes());
            state.extend(block.to_le_bytes());
            state.extend(&content[..]);
        }
    }

    /// What [`M1Store::save_into`] appended, or `None` for invalid data.
    pub fn load(state: &[u8]) -> Option<Self> {
        let (entries, rest) = state.as_chunks::<{ 8 + BLOCK }>();
        let mut store = Self::default();
        for entry in entries {
            store
                .write(le32(entry), u64::from(le32(&entry[4..])), &entry[8..])
                .ok()?;
        }
        rest.is_empty().then_some(store)
    }
}
