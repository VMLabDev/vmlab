//! Namespace 2 of the Apple M1's ANS2, the panic log (phase macos-m1, card
//! #3104, stop G660).
//!
//! Why: a real M1 has two small namespaces beside its disk. The registry
//! of macOS on a J293 names them (class and property names only, `ioreg`):
//! 2 is the one of the panic log, 3 is one that this model leaves inactive.
//! At each start the program of macOS that collects the logs of a panic
//! asks for the service of namespace 2 and waits for it. Where identify
//! says that the namespace is inactive the service never comes, and the
//! program ends itself with a trap 120 seconds later, again and again.
//!
//! The size is that of `nvme0n2` under Linux on the M1: 3 MiB, whatever
//! the size of the disk (public listings of `lsblk` on Mac minis and
//! MacBooks, among them issue 181 of AsahiLinux/asahi-installer).
//!
//! Ours (mark D): the content is zeros at first. It is in the memory of
//! the machine, as its NOR flash is: a reset keeps it, so that the start
//! after a panic finds what the kernel wrote, and a snapshot has it. It is
//! gone when vmlab-hv ends.

use std::collections::BTreeMap;

use super::{le32, status};

/// The namespace's number.
pub const NSID: u32 = 2;
/// The size of a block, that of namespace 1 on the M1.
pub const BLOCK: usize = 4096;
/// The number of blocks: 3 MiB.
pub const BLOCKS: u64 = 768;

/// The blocks that the guest wrote. The others are zeros.
#[derive(Default)]
pub struct PanicLog(BTreeMap<u32, Box<[u8]>>);

impl PanicLog {
    /// The numbers of `count` blocks from `slba` on.
    fn range(slba: u64, count: u64) -> Result<std::ops::Range<u32>, u16> {
        match slba.checked_add(count) {
            Some(end) if end <= BLOCKS => Ok(slba as u32..end as u32),
            _ => Err(status::LBA_RANGE),
        }
    }

    pub fn read(&self, slba: u64, count: u64) -> Result<Vec<u8>, u16> {
        let range = Self::range(slba, count)?;
        let mut data = vec![0; range.len() * BLOCK];
        for (&block, content) in self.0.range(range.clone()) {
            let at = (block - range.start) as usize * BLOCK;
            data[at..at + BLOCK].copy_from_slice(content);
        }
        Ok(data)
    }

    /// Write whole blocks from `slba` on.
    pub fn write(&mut self, slba: u64, data: &[u8]) -> Result<(), u16> {
        let range = Self::range(slba, (data.len() / BLOCK) as u64)?;
        for (block, content) in range.zip(data.chunks_exact(BLOCK)) {
            self.0.insert(block, content.into());
        }
        Ok(())
    }

    pub fn zero(&mut self, slba: u64, count: u64) -> Result<(), u16> {
        let range = Self::range(slba, count)?;
        self.0.retain(|block, _| !range.contains(block));
        Ok(())
    }

    /// The blocks that were written, each after its number: nothing for a
    /// namespace that nobody wrote.
    pub fn save(&self) -> Vec<u8> {
        let mut state = Vec::with_capacity(self.0.len() * (4 + BLOCK));
        for (block, content) in &self.0 {
            state.extend(block.to_le_bytes());
            state.extend(&content[..]);
        }
        state
    }

    /// What [`PanicLog::save`] gave, or `None` when `state` is no such
    /// thing.
    pub fn load(state: &[u8]) -> Option<Self> {
        let (entries, rest) = state.as_chunks::<{ 4 + BLOCK }>();
        let mut log = Self::default();
        for entry in entries {
            log.write(u64::from(le32(entry)), &entry[4..]).ok()?;
        }
        rest.is_empty().then_some(log)
    }
}
