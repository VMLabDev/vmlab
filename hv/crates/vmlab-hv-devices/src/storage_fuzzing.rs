//! What the storage fuzz targets share (card #2562, the storage part of
//! finding N2 of `docs/reviews/fuzz-coverage.md`): an input read as a script,
//! a guest-memory image, an in-memory disk and interrupt sinks that count.
//!
//! A target's input is one byte or more of setup, then a script of
//! operations: register reads and writes, writes of guest memory, resets,
//! snapshot round trips and media changes. Each device has its own body
//! (`ahci::fuzzing`, `ide::fuzzing`, `virtio::block_fuzzing`), which
//! `fuzz/fuzz_targets/` compiles with this module and the device model by
//! their paths, and which the tests of this crate run over a seeded mutator,
//! so the merge bar fuzzes the models too.
//!
//! The oracle, beyond a panic, a sanitizer report and libFuzzer's limits:
//! a disk request is never outside the disk, a snapshot of the device
//! restores into the device, and saving it again gives the same bytes.

use std::fs::File;
use std::os::fd::FromRawFd;
use std::os::unix::fs::FileExt;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use vm_memory::{Bytes, GuestAddress};

use crate::{GuestMemory, IrqLine, MsiMessage, MsiSink, VirtioInterrupt};

/// The operations one input runs at most, so that an input of many small
/// operations ends well inside libFuzzer's time limit.
pub const MAX_OPS: usize = 512;

/// The regions of the guest-memory image: two that touch, so that a buffer
/// can cross from one mapping into the next, then a hole, then a third.
pub const REGIONS: [(u64, usize); 3] = [(0, 0x4_0000), (0x4_0000, 0x4_0000), (0x10_0000, 0x1_0000)];

/// The bytes of the guest-memory image in all.
pub const MEMORY: usize = 0x4_0000 + 0x4_0000 + 0x1_0000;

/// An input, read from the front. Every read past the end gives `None`.
pub struct Input<'a>(&'a [u8]);

impl<'a> Input<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self(data)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn bytes(&mut self, len: usize) -> Option<&'a [u8]> {
        if self.0.len() < len {
            return None;
        }
        let (head, rest) = self.0.split_at(len);
        self.0 = rest;
        Some(head)
    }

    /// Up to `len` bytes: what remains when fewer do.
    pub fn up_to(&mut self, len: usize) -> &'a [u8] {
        let len = len.min(self.0.len());
        self.bytes(len).unwrap_or_default()
    }

    pub fn u8(&mut self) -> Option<u8> {
        self.bytes(1).map(|b| b[0])
    }

    pub fn u16(&mut self) -> Option<u16> {
        self.bytes(2).map(|b| u16::from_le_bytes([b[0], b[1]]))
    }

    pub fn u32(&mut self) -> Option<u32> {
        self.bytes(4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
    }

    pub fn u64(&mut self) -> Option<u64> {
        self.bytes(8)
            .map(|b| u64::from_le_bytes(b.try_into().unwrap()))
    }

    /// An access width: 1, 2, 4 or 8 bytes by the low two bits of `pick`.
    pub fn width(pick: u8) -> usize {
        1 << (pick & 3)
    }
}

/// A fresh guest-memory image of [`REGIONS`], all zero.
pub fn memory() -> GuestMemory {
    let ranges: Vec<_> = REGIONS
        .iter()
        .map(|&(start, len)| (GuestAddress(start), len))
        .collect();
    GuestMemory::from_ranges(&ranges).expect("map the guest-memory image")
}

/// The guest address of byte `offset` of the image, counted over its
/// regions in order and wrapping, so that every offset lands in memory.
pub fn address(offset: u32) -> u64 {
    let mut offset = offset as usize % MEMORY;
    for &(start, len) in &REGIONS {
        if offset < len {
            return start + offset as u64;
        }
        offset -= len;
    }
    unreachable!("the offset is reduced modulo the image size")
}

/// Write `bytes` into the image from the byte `offset` names, cut where
/// the guest memory ends.
pub fn fill(memory: &GuestMemory, offset: u32, bytes: &[u8]) {
    let mut at = address(offset);
    let mut bytes = bytes;
    while !bytes.is_empty() {
        let Some(&(start, len)) = REGIONS
            .iter()
            .find(|&&(start, len)| at >= start && at < start + len as u64)
        else {
            return;
        };
        let room = (start + len as u64 - at) as usize;
        let n = room.min(bytes.len());
        memory
            .write_slice(&bytes[..n], GuestAddress(at))
            .expect("a write inside a region");
        bytes = &bytes[n..];
        at += n as u64;
    }
}

/// How [`MemDisk::read_into`] hands its bytes to the reader.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ReadMode {
    /// Through `read_at` and the target's `write_all`, the trait's default.
    Buffered,
    /// The target reads the backing file itself (`ReadTarget::read_file`),
    /// as the raw image does.
    File,
    /// Zero blocks through `ReadTarget::zero`, the rest through
    /// `write_all`, as a sparse qcow2 does.
    Sparse,
}

impl ReadMode {
    pub fn from_bits(bits: u8) -> Self {
        match bits % 3 {
            0 => Self::Buffered,
            1 => Self::File,
            _ => Self::Sparse,
        }
    }
}

/// A disk image in a memfd: sparse, so it may claim any size, and nowhere
/// on the host's file systems.
///
/// A request outside the disk is a fault of the model, which must check
/// the range against the disk's size: it panics.
pub struct MemDisk {
    file: File,
    size: u64,
    read_only: bool,
    mode: ReadMode,
    flushes: Arc<AtomicUsize>,
}

impl MemDisk {
    pub fn new(size: u64, read_only: bool, mode: ReadMode) -> Self {
        // SAFETY: a NUL-terminated name and no flags; the result is checked
        // before it is used.
        let fd = unsafe { libc::memfd_create(c"vmlab-fuzz-disk".as_ptr(), libc::MFD_CLOEXEC) };
        assert!(fd >= 0, "memfd_create: {}", std::io::Error::last_os_error());
        // SAFETY: `fd` is a fresh descriptor that nothing else owns.
        let file = unsafe { File::from_raw_fd(fd) };
        file.set_len(size).expect("size the memfd");
        Self {
            file,
            size,
            read_only,
            mode,
            flushes: Arc::default(),
        }
    }

    /// Fill the start of the disk, as an image with contents.
    pub fn with_contents(self, bytes: &[u8]) -> Self {
        let n = (bytes.len() as u64).min(self.size) as usize;
        self.file
            .write_all_at(&bytes[..n], 0)
            .expect("write the memfd");
        self
    }

    pub fn boxed(self) -> Box<dyn vmlab_disk::DiskImage> {
        Box::new(self)
    }

    fn check(&self, offset: u64, len: u64) {
        assert!(
            offset.checked_add(len).is_some_and(|end| end <= self.size),
            "a disk request outside the disk: {len} bytes at {offset} of {}",
            self.size
        );
    }
}

impl vmlab_disk::DiskImage for MemDisk {
    fn size(&self) -> u64 {
        self.size
    }
    fn read_only(&self) -> bool {
        self.read_only
    }
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> vmlab_disk::Result<()> {
        self.check(offset, buf.len() as u64);
        self.file.read_exact_at(buf, offset)?;
        Ok(())
    }
    fn read_into(
        &mut self,
        offset: u64,
        len: usize,
        target: &mut dyn vmlab_disk::ReadTarget,
    ) -> vmlab_disk::Result<()> {
        self.check(offset, len as u64);
        match self.mode {
            ReadMode::Buffered => {
                let mut scratch = vec![0; len.min(1 << 16)];
                let mut done = 0;
                while done < len {
                    let n = (len - done).min(scratch.len());
                    self.file
                        .read_exact_at(&mut scratch[..n], offset + done as u64)?;
                    target.write_all(&scratch[..n])?;
                    done += n;
                }
                Ok(())
            }
            ReadMode::File => target.read_file(&self.file, offset, len),
            ReadMode::Sparse => {
                let mut block = [0; 4096];
                let mut done = 0;
                while done < len {
                    let n = (len - done).min(block.len());
                    self.file
                        .read_exact_at(&mut block[..n], offset + done as u64)?;
                    if block[..n].iter().all(|&b| b == 0) {
                        target.zero(n)?;
                    } else {
                        target.write_all(&block[..n])?;
                    }
                    done += n;
                }
                Ok(())
            }
        }
    }
    fn write_at(&mut self, offset: u64, buf: &[u8]) -> vmlab_disk::Result<()> {
        self.check(offset, buf.len() as u64);
        if self.read_only {
            return Err(vmlab_disk::Error::ReadOnly);
        }
        self.file.write_all_at(buf, offset)?;
        Ok(())
    }
    fn flush(&mut self) -> vmlab_disk::Result<()> {
        self.flushes.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
    fn discard(&mut self, offset: u64, len: u64) -> vmlab_disk::Result<()> {
        self.check(offset, len);
        if self.read_only {
            return Err(vmlab_disk::Error::ReadOnly);
        }
        Ok(())
    }
    fn snapshots(&self) -> vmlab_disk::Result<Vec<vmlab_disk::SnapshotInfo>> {
        Ok(Vec::new())
    }
    fn snapshot_create(&mut self, _: &str, _: u64, _: u64) -> vmlab_disk::Result<()> {
        Err(vmlab_disk::Error::Unsupported("fuzz disk snapshots".into()))
    }
    fn snapshot_apply(&mut self, _: &str) -> vmlab_disk::Result<vmlab_disk::SnapshotInfo> {
        Err(vmlab_disk::Error::Unsupported("fuzz disk snapshots".into()))
    }
    fn snapshot_delete(&mut self, _: &str) -> vmlab_disk::Result<()> {
        Err(vmlab_disk::Error::Unsupported("fuzz disk snapshots".into()))
    }
    fn write_vmstate(&mut self, _: u64, _: &[u8]) -> vmlab_disk::Result<()> {
        Err(vmlab_disk::Error::Unsupported("fuzz disk vmstate".into()))
    }
    fn read_vmstate(&mut self, _: u64, _: &mut [u8]) -> vmlab_disk::Result<()> {
        Err(vmlab_disk::Error::Unsupported("fuzz disk vmstate".into()))
    }
}

/// An interrupt sink of every kind a storage model uses, counting what it
/// is given.
#[derive(Default)]
pub struct Interrupts {
    pub edges: AtomicUsize,
}

impl IrqLine for Interrupts {
    fn set_level(&self, high: bool) {
        if high {
            self.edges.fetch_add(1, Ordering::Relaxed);
        }
    }
}

impl MsiSink for Interrupts {
    fn signal(&self, _: MsiMessage) {
        self.edges.fetch_add(1, Ordering::Relaxed);
    }
}

impl VirtioInterrupt for Interrupts {
    fn notify_queue(&self, _: u16) {
        self.edges.fetch_add(1, Ordering::Relaxed);
    }
    fn notify_config(&self) {
        self.edges.fetch_add(1, Ordering::Relaxed);
    }
}

/// A disk size the setup byte picks: a few sectors, a disk of a common
/// size, or the largest one the model admits, so that the range checks meet
/// both ends. `unit` is the sector size, `max` the most sectors.
pub fn disk_size(pick: u8, unit: u64, max: u64) -> u64 {
    let sectors = match pick % 4 {
        0 => 1 + u64::from(pick >> 2) % 64,
        1 => 2048,
        2 => max,
        _ => max - u64::from(pick >> 2),
    };
    sectors.clamp(1, max) * unit
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A seeded input of `len` bytes for the bodies' tests, aimed at the
    /// small values a script reads as operations and offsets more often
    /// than at random bytes.
    pub fn input(mutator: &mut crate::apple::agx::fuzzing::Mutator, len: usize) -> Vec<u8> {
        (0..len)
            .map(|_| {
                let pick = mutator.step();
                match pick % 4 {
                    0 => 0,
                    1 => (pick >> 8) as u8 % 16,
                    _ => (pick >> 16) as u8,
                }
            })
            .collect()
    }

    #[test]
    fn every_image_offset_lands_in_guest_memory() {
        let memory = memory();
        for offset in [0, 0x3_ffff, 0x4_0000, 0x7_ffff, 0x8_0000, u32::MAX] {
            let at = address(offset);
            assert!(
                memory.read_obj::<u8>(GuestAddress(at)).is_ok(),
                "{offset:#x}"
            );
        }
        // A fill that crosses from the second region into the hole stops there.
        fill(&memory, 0x7_fffe, &[1, 2, 3, 4]);
        assert_eq!(memory.read_obj::<u8>(GuestAddress(0x7_ffff)).unwrap(), 2);
    }

    #[test]
    #[should_panic(expected = "outside the disk")]
    fn the_disk_refuses_a_request_past_its_end() {
        use vmlab_disk::DiskImage as _;
        let mut disk = MemDisk::new(4096, false, ReadMode::Buffered);
        let _ = disk.read_at(4095, &mut [0; 2]);
    }
}
