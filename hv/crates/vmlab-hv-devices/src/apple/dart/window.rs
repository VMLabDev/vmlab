//! The bus address space of one stream of a DART, as memory that a device
//! model takes in place of guest RAM (K1, "the seam": a wrapper of guest
//! memory). The device reads and writes it as it reads and writes RAM, so
//! no device model changes to sit behind a DART.
//!
//! The window is one mapping as large as the output addresses (64 GiB of
//! address space, reserved without memory). Each page of the stream's TLB
//! is the guest RAM page that it translates to, mapped again from the
//! memfd behind RAM: shared when the device may write it, private when it
//! may not, so that a write there lands in a private copy. Every other
//! page is private anonymous memory, which reads zeros. A load of the TLB
//! replaces the pages that changed with `MAP_FIXED`, which a device thread
//! copying there at the same time sees as the old page or the new one.
//!
//! vm-memory tells the window of each write that a device makes through it
//! (`WriteDiscard::watch`). A write to a page that the TLB maps writable is
//! passed on to the RAM region that the page is in, whose watch keeps an
//! emulated CPU's translated code honest. A write anywhere else is dropped
//! (`MADV_DONTNEED` gives the page back its shared or zero content) and
//! reported to the DART's error register.

use std::os::fd::AsRawFd;
use std::sync::Arc;

use parking_lot::Mutex;
use vm_memory::bitmap::Bitmap;
use vm_memory::{GuestAddress, GuestMemoryBackend as _, GuestMemoryRegion as _};

use super::{Errors, Fault, OUTPUT_BITS, PAGE, PAGE_SHIFT, TTBRS, Tlb};
use crate::{DeviceError, GuestMemory};

/// The size of a window: every output address.
pub const SIZE: u64 = 1 << OUTPUT_BITS;
const HOST_PAGE: u64 = 4096;

/// What the watch of a window reads: the TLB that a load put there, and
/// the TTBRs that it was made from, for the code of a fault.
struct State {
    tlb: Tlb,
    ttbr: [u32; TTBRS],
}

/// The bus address space of one stream.
pub struct Window {
    mem: GuestMemory,
    ram: GuestMemory,
    base: usize,
    state: Arc<Mutex<State>>,
}

impl Window {
    /// The window of `stream`, over guest RAM `ram`, reporting the writes
    /// that it drops to `errors`.
    pub(crate) fn new(
        ram: GuestMemory,
        stream: usize,
        errors: Arc<Mutex<Errors>>,
    ) -> Result<Self, DeviceError> {
        for region in ram.iter() {
            if region.file_offset().is_none() {
                return Err(DeviceError::Memory(format!(
                    "a DART window maps guest RAM again, and the RAM at {:#x} is not mapped \
                     from a file",
                    region.start_addr().0
                )));
            }
            if region.start_addr().0 % PAGE != 0 || region.len() % PAGE != 0 {
                return Err(DeviceError::Memory(format!(
                    "the RAM at {:#x} is not in whole DART pages",
                    region.start_addr().0
                )));
            }
        }
        let mem = GuestMemory::from_ranges(&[(GuestAddress(0), SIZE as usize)])
            .map_err(|e| DeviceError::Memory(format!("reserving a DART window: {e}")))?;
        let region = mem.iter().next().expect("one region");
        let base = region.as_ptr() as usize;
        // SAFETY: the whole mapping that `mem` owns.
        unsafe {
            libc::madvise(
                base as *mut libc::c_void,
                SIZE as usize,
                libc::MADV_DONTDUMP,
            )
        };
        let state = Arc::new(Mutex::new(State {
            tlb: Tlb::Off,
            ttbr: [0; TTBRS],
        }));
        let watch = {
            let state = state.clone();
            let ram = ram.clone();
            move |offset: usize, len: usize| {
                wrote(
                    &state,
                    &ram,
                    &errors,
                    base,
                    stream,
                    offset as u64,
                    len as u64,
                );
            }
        };
        if !region.get_mmap().bitmap().watch(Box::new(watch)) {
            return Err(DeviceError::Memory(
                "a DART window has a watch already".into(),
            ));
        }
        Ok(Self {
            mem,
            ram,
            base,
            state,
        })
    }

    /// The memory that the device behind the stream is given.
    pub fn memory(&self) -> GuestMemory {
        self.mem.clone()
    }

    /// The TLB now.
    pub fn tlb(&self) -> Tlb {
        self.state.lock().tlb.clone()
    }

    /// Put `tlb`, made from the TTBRs `ttbr`, in the window.
    pub(crate) fn load(&mut self, tlb: Tlb, ttbr: [u32; TTBRS]) -> Result<(), DeviceError> {
        let mut state = self.state.lock();
        state.ttbr = ttbr;
        if state.tlb == tlb {
            return Ok(());
        }
        match (&state.tlb, &tlb) {
            (Tlb::Translate(old), Tlb::Translate(new)) => {
                let gone: Vec<u64> = old
                    .keys()
                    .filter(|page| !new.contains_key(page))
                    .copied()
                    .collect();
                for (start, count) in runs(&gone) {
                    self.unmap(start << PAGE_SHIFT, count << PAGE_SHIFT)?;
                }
                let changed: Vec<(u64, super::Page)> = new
                    .iter()
                    .filter(|(page, entry)| old.get(page) != Some(entry))
                    .map(|(page, entry)| (*page, *entry))
                    .collect();
                self.map_pages(&changed)?;
            }
            _ => {
                self.unmap(0, SIZE)?;
                match &tlb {
                    Tlb::Off => {}
                    Tlb::Bypass => {
                        for region in self.ram.iter() {
                            let start = region.start_addr().0;
                            let end = (start + region.len()).min(SIZE);
                            if start < end {
                                self.map_ram(start, start, end - start, true)?;
                            }
                        }
                    }
                    Tlb::Translate(pages) => {
                        let pages: Vec<(u64, super::Page)> =
                            pages.iter().map(|(page, entry)| (*page, *entry)).collect();
                        self.map_pages(&pages)?;
                    }
                }
            }
        }
        state.tlb = tlb;
        Ok(())
    }

    /// Map `pages`, sorted by bus page, joining the ones that follow each
    /// other in both address spaces into one mapping.
    fn map_pages(&self, pages: &[(u64, super::Page)]) -> Result<(), DeviceError> {
        let mut at = 0;
        while at < pages.len() {
            let (first, entry) = pages[at];
            let mut count = 1;
            while let Some((page, next)) = pages.get(at + count)
                && *page == first + count as u64
                && next.write == entry.write
                && next.address == entry.address + count as u64 * PAGE
                && self.same_region(entry.address, next.address)
            {
                count += 1;
            }
            let iova = first << PAGE_SHIFT;
            if iova < SIZE {
                if self.same_region(entry.address, entry.address) {
                    self.map_ram(iova, entry.address, count as u64 * PAGE, entry.write)?;
                } else {
                    log::warn!(
                        "dart: bus address {iova:#x} maps {:#x}, which is not RAM: no device \
                         reaches it",
                        entry.address
                    );
                    self.unmap(iova, count as u64 * PAGE)?;
                }
            }
            at += count;
        }
        Ok(())
    }

    /// Whether both addresses are in the same RAM region.
    fn same_region(&self, a: u64, b: u64) -> bool {
        match (
            self.ram.find_region(GuestAddress(a)),
            self.ram.find_region(GuestAddress(b)),
        ) {
            (Some(x), Some(y)) => x.start_addr() == y.start_addr(),
            _ => false,
        }
    }

    /// Map the RAM at `address`, `len` bytes in one region, at bus address
    /// `iova`.
    fn map_ram(&self, iova: u64, address: u64, len: u64, write: bool) -> Result<(), DeviceError> {
        let region = self
            .ram
            .find_region(GuestAddress(address))
            .ok_or_else(|| DeviceError::Memory(format!("{address:#x} is not RAM")))?;
        let file = region.file_offset().expect("checked in new");
        let offset = file.start() + (address - region.start_addr().0);
        let sharing = if write {
            libc::MAP_SHARED
        } else {
            libc::MAP_PRIVATE
        };
        // SAFETY: the target is whole pages inside the mapping that
        // `self.mem` owns and keeps until it drops; MAP_FIXED replaces them
        // atomically. The file is the memfd of guest RAM, which covers the
        // offset, and its region outlives this call.
        let mapped = unsafe {
            libc::mmap(
                (self.base + iova as usize) as *mut libc::c_void,
                len as usize,
                libc::PROT_READ | libc::PROT_WRITE,
                sharing | libc::MAP_FIXED | libc::MAP_NORESERVE,
                file.file().as_raw_fd(),
                offset as libc::off_t,
            )
        };
        self.mapped(mapped, len)
    }

    /// Give the bus addresses `iova` to `iova + len` back to zeros.
    fn unmap(&self, iova: u64, len: u64) -> Result<(), DeviceError> {
        // SAFETY: as in `map_ram`, with anonymous memory.
        let mapped = unsafe {
            libc::mmap(
                (self.base + iova as usize) as *mut libc::c_void,
                len as usize,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_FIXED | libc::MAP_NORESERVE,
                -1,
                0,
            )
        };
        self.mapped(mapped, len)
    }

    fn mapped(&self, mapped: *mut libc::c_void, len: u64) -> Result<(), DeviceError> {
        if mapped == libc::MAP_FAILED {
            return Err(DeviceError::Memory(format!(
                "mapping a DART window: {}",
                std::io::Error::last_os_error()
            )));
        }
        // SAFETY: the range just mapped. A new mapping does not inherit the
        // advice of the one that it replaced.
        unsafe { libc::madvise(mapped, len as usize, libc::MADV_DONTDUMP) };
        Ok(())
    }
}

/// Sorted pages as runs of (first, count).
fn runs(pages: &[u64]) -> Vec<(u64, u64)> {
    let mut runs: Vec<(u64, u64)> = Vec::new();
    for &page in pages {
        match runs.last_mut() {
            Some((first, count)) if *first + *count == page => *count += 1,
            _ => runs.push((page, 1)),
        }
    }
    runs
}

/// A device wrote `len` bytes at bus address `offset` of the window.
fn wrote(
    state: &Mutex<State>,
    ram: &GuestMemory,
    errors: &Mutex<Errors>,
    base: usize,
    stream: usize,
    offset: u64,
    len: u64,
) {
    if len == 0 {
        return;
    }
    let state = state.lock();
    let end = offset.saturating_add(len).min(SIZE);
    let mut at = offset;
    while at < end {
        let page = at >> PAGE_SHIFT;
        let to = ((page + 1) << PAGE_SHIFT).min(end);
        let target = match &state.tlb {
            Tlb::Off => Err(Fault::NoTtbr),
            Tlb::Bypass => Ok(at),
            Tlb::Translate(pages) => match pages.get(&page) {
                Some(entry) if entry.write => Ok(entry.address + (at & (PAGE - 1))),
                Some(_) => Err(Fault::Write),
                None => Err(super::walk(ram, &state.ttbr, at)
                    .err()
                    .unwrap_or(Fault::NoPte)),
            },
        };
        match target {
            Ok(address) => match ram.find_region(GuestAddress(address)) {
                Some(region) => region.get_mmap().bitmap().mark_dirty(
                    (address - region.start_addr().0) as usize,
                    (to - at) as usize,
                ),
                // Bypass to what is not RAM reaches nothing.
                None => discard(base, at, to),
            },
            Err(fault) => {
                discard(base, at, to);
                errors.lock().report(stream, at, fault);
            }
        }
        at = to;
    }
}

/// Drop what a write left at bus addresses `from` to `to`, inside one DART
/// page: its host pages go back to what they map.
fn discard(base: usize, from: u64, to: u64) {
    let start = from & !(HOST_PAGE - 1);
    let end = to.next_multiple_of(HOST_PAGE);
    // SAFETY: whole host pages inside one DART page of the window, all of
    // which hold the same kind of mapping; MADV_DONTNEED keeps the mapping
    // and drops only private copies.
    unsafe {
        libc::madvise(
            (base + start as usize) as *mut libc::c_void,
            (end - start) as usize,
            libc::MADV_DONTNEED,
        )
    };
}
