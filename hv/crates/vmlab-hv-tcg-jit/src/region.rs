//! The code region (DESIGN.md H13b to H13d, Q3): one `memfd` mapped twice,
//! a view that is readable and writable where the emitter writes, and a
//! view that is readable and executable where the CPU runs. No page is
//! writable and executable in one mapping.
//!
//! The region is a bump allocator over its parts, one after another.
//! When the part that it writes into is full, it goes on to the next one,
//! the part written longest ago, and drops the code in it: the generation
//! of that part moves on, and a block whose code is of an older generation
//! has none (H13c). The code of the other parts stays (card J11).
//!
//! Both views ask for huge pages (card #3008). A guest that boots macOS runs
//! code all over hundreds of MiB of the region, and the host CPU keeps the
//! addresses of a few MiB of small pages.
//!
//! Who writes first into a huge page makes it, and the kernel can compact the
//! memory of the host for it: it moves pages of other processes and waits for
//! a GPU that has them mapped. A vCPU stood up to 2.25 s in that, and a guest
//! whose vCPU holds a lock gives up after 0.125 s (macos-m1 card #3655). So
//! the writable view of a region that CPUs share asks for no huge pages. A
//! thread of its own makes those of the next parts through a third view
//! (`Warmer`), and a CPU that comes before it gets small pages at once.
//!
//! The CPUs of a machine can share one region (macos-m1 card #3145): each has
//! a `Region` of its own that is a view of the same mappings, and writes into
//! parts that it took from the `Pool` and that no other view writes. Each part
//! has a generation that all views read. The owner of the CPUs drops a part
//! (`Pool::drop_code`) and gives it back for new code when no CPU can run the
//! old one any more (`Pool::give`, card #3146), or drops all code at once
//! while no CPU runs (`Pool::empty`), and each view then starts again
//! (`Region::renew`).
//!
//! Sources read: the Linux man pages of `memfd_create(2)`, `mmap(2)`,
//! `madvise(2)` and `ftruncate(2)`.

use std::collections::VecDeque;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;

/// `MFD_EXEC` of Linux 6.3: the file may be mapped executable also where
/// `vm.memfd_noexec` would refuse it. An older kernel rejects the flag, and
/// the region asks again without it.
const MFD_EXEC: libc::c_uint = 0x10;

/// The generations of every region of the process. A region that a CPU
/// makes after it dropped another can be mapped at the same address, so a
/// generation is never used twice: an entry of the dropped region is then
/// of no region.
static GENERATIONS: AtomicU64 = AtomicU64::new(1);

fn new_generation() -> u64 {
    GENERATIONS.fetch_add(1, Ordering::Relaxed)
}

/// The bytes of a part of a region (3e DESIGN.md H13c, card J11). Code is
/// written into one part after another, and a full region drops only the
/// part that it writes into next, the one written longest ago. A drop cuts
/// every link into the part while the vCPU waits: with parts of 64 MiB it
/// took 8 to 17 ms (card #2967). A power of two: a jump that misses the jump
/// cache asks for the part of its target.
const PART_BYTES: usize = 4 << 20;
/// The fewest parts: those of a small region are smaller.
const FEWEST_PARTS: usize = 4;

/// The size of a huge page of the host, and what a view that can hold one is
/// aligned to: the kernel uses a huge page only where the address and the
/// place in the file agree modulo its size.
pub(crate) const HUGE_PAGE: usize = 2 << 20;

/// Map the first `len` bytes of `fd` at an address that the kernel picks. A
/// view of a huge page or more is aligned to one, and asks for huge pages
/// when `huge`.
fn map_view(
    fd: libc::c_int,
    len: usize,
    protection: libc::c_int,
    huge: bool,
) -> io::Result<*mut u8> {
    let map = |address: *mut libc::c_void, len, protection, flags, fd| {
        // SAFETY: a new mapping, at an address that the kernel picks or, with
        // `MAP_FIXED`, inside the reservation made below. It aliases no Rust
        // object.
        let address = unsafe { libc::mmap(address, len, protection, flags, fd, 0) };
        if address == libc::MAP_FAILED {
            Err(io::Error::last_os_error())
        } else {
            Ok(address)
        }
    };
    if len < HUGE_PAGE {
        return map(std::ptr::null_mut(), len, protection, libc::MAP_SHARED, fd)
            .map(<*mut _>::cast);
    }
    let span = len + HUGE_PAGE;
    let reserve = libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE;
    let start = map(std::ptr::null_mut(), span, libc::PROT_NONE, reserve, -1)?;
    let lead = start.align_offset(HUGE_PAGE);
    let view = start.wrapping_byte_add(lead);
    let mapped = map(
        view,
        len,
        protection,
        libc::MAP_SHARED | libc::MAP_FIXED,
        fd,
    );
    // SAFETY: the ranges are inside the reservation, which only this function
    // knows: all of it when the view was not mapped, else what is before and
    // after the view. The advice changes no content, and a host that refuses
    // it keeps small pages.
    unsafe {
        if mapped.is_err() {
            libc::munmap(start, span);
        } else {
            if lead > 0 {
                libc::munmap(start, lead);
            }
            libc::munmap(view.wrapping_byte_add(len), span - lead - len);
            if huge {
                libc::madvise(view, len, libc::MADV_HUGEPAGE);
            }
        }
    }
    mapped.map(<*mut _>::cast)
}

/// One part of a region.
#[derive(Clone, Copy, Debug, Default)]
struct Part {
    /// Its first byte, and the first after the code in it.
    start: usize,
    end: usize,
}

/// The two views of a memfd, which every `Region` of it keeps mapped.
struct Mapping {
    fd: libc::c_int,
    write: *mut u8,
    exec: *mut u8,
    len: usize,
}

// SAFETY: plain memory and a descriptor. Who writes which bytes is the
// matter of the regions: each writes only into its own parts.
unsafe impl Send for Mapping {}
// SAFETY: as above.
unsafe impl Sync for Mapping {}

impl Mapping {
    /// Write the displacement of a jump at `offset`: one store of four bytes.
    ///
    /// # Panics
    /// When the bytes are not inside the views.
    fn patch(&self, offset: usize, displacement: i32) {
        assert!(offset < self.len && self.len - offset >= 4);
        // SAFETY: the bytes are inside the writable view (checked above), and
        // the callers name those of a jump of theirs. An `asm!`, because the
        // place is not always at a multiple of 4, and Rust has no other store
        // of four bytes there that is sure to be one instruction.
        unsafe {
            std::arch::asm!(
                "mov dword ptr [{at}], {displacement:e}",
                at = in(reg) self.write.add(offset),
                displacement = in(reg) displacement,
                options(nostack, preserves_flags),
            );
        }
    }

    /// The four bytes at `offset`, by one load: another CPU can write them.
    ///
    /// # Panics
    /// When the bytes are not inside the views.
    #[inline]
    fn displacement(&self, offset: usize) -> i32 {
        assert!(offset < self.len && self.len - offset >= 4);
        let displacement: i32;
        // SAFETY: the bytes are inside the writable view (checked above). An
        // `asm!`, as in `patch`.
        unsafe {
            std::arch::asm!(
                "mov {displacement:e}, dword ptr [{at}]",
                at = in(reg) self.write.add(offset),
                displacement = out(reg) displacement,
                options(nostack, preserves_flags, readonly),
            );
        }
        displacement
    }
}

/// The parts of a region that more than one CPU writes code into.
pub struct Pool {
    mapping: Arc<Mapping>,
    floor: usize,
    part_shift: u32,
    generations: Arc<[AtomicU64]>,
    /// The parts that a view can take, the one that is free for longest
    /// first.
    free: Mutex<VecDeque<usize>>,
    /// The parts that held code before: a CPU may have read the old bytes
    /// ahead (`Region::reused`).
    used: Box<[AtomicBool]>,
    /// `None`: the host did not give the view or the thread, or the region is
    /// smaller than a huge page.
    warmer: Option<Warmer>,
}

/// The thread that makes the huge pages of the parts of a pool that no CPU
/// wrote into yet. It touches one byte of each through a view of its own, so
/// its page faults hold no lock of the views that the CPUs use.
struct Warmer {
    /// The parts up to this one are to be made, and the end of the thread.
    wanted: Arc<(Mutex<(usize, bool)>, Condvar)>,
    /// The parts that are made, counted from the first.
    made: Arc<AtomicUsize>,
    ahead: usize,
    thread: Option<JoinHandle<()>>,
}

/// The view of a `Warmer`.
struct WarmView {
    at: *mut u8,
    /// Keeps the file and its length.
    mapping: Arc<Mapping>,
}

// SAFETY: plain memory, which the thread that has the view touches only by
// atomic operations that change nothing.
unsafe impl Send for WarmView {}

impl WarmView {
    /// Make the pages of the bytes `start` to `end`.
    fn touch(&self, start: usize, end: usize) {
        let end = end.min(self.mapping.len);
        if start < end {
            // SAFETY: inside the view, which stays mapped as long as `self`.
            unsafe { touch(self.at.add(start), end - start) };
        }
    }
}

/// Keep the pages of a mapping in memory from their first touch on, and say
/// whether the host does.
///
/// A huge page that the host swaps out comes back as small ones, which it
/// moves again (card #3695). An account whose limit of locked memory
/// (`RLIMIT_MEMLOCK`) is under `len` gets a refusal, and the pages stay like
/// those of any program.
///
/// # Safety
/// The mapping of the caller has the `len` bytes at `at`.
pub unsafe fn keep(at: *mut u8, len: usize) -> bool {
    // SAFETY: the call changes no content.
    unsafe { libc::mlock2(at.cast(), len, libc::MLOCK_ONFAULT) == 0 }
}

/// How long [`make_pages`] may ask the host again, before a guest runs.
pub(crate) const PATIENCE: std::time::Duration = std::time::Duration::from_secs(3);

/// [`touch`], and huge pages also where the host has no free one at this
/// moment (card #3695).
///
/// A page fault that finds no free block of 2 MiB takes small pages and says
/// nothing. `MADV_COLLAPSE` moves them into a huge page, or says that there is
/// none. The host makes free blocks all the time, so this asks again for as
/// long as `patience`. What is not huge then stays small.
///
/// Only for a time in which no guest runs: to make a free block the host moves
/// small pages, also those that a vCPU needs. While a guest runs, a page fault
/// has to do.
///
/// # Safety
/// As for [`touch`].
pub(crate) unsafe fn make_pages(at: *mut u8, len: usize, patience: std::time::Duration) {
    // SAFETY: the caller's promise.
    unsafe { touch(at, len) };
    let end = std::time::Instant::now() + patience;
    // SAFETY: the bytes are mapped. The call keeps their content. A range that
    // is on huge pages already gets a yes.
    while unsafe { libc::madvise(at.cast(), len, libc::MADV_COLLAPSE) } != 0 {
        // Another refusal than "no free block" stays: a kernel without the
        // call, or a host whose settings forbid huge pages.
        let refusal = std::io::Error::last_os_error().raw_os_error();
        let again = matches!(refusal, Some(libc::ENOMEM | libc::EAGAIN));
        if !again || std::time::Instant::now() >= end {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// Make the pages of the `len` bytes at `at`, and change nothing in them.
///
/// An `asm!`, because an atomic of Rust that changes nothing is no write for
/// the compiler: a release build had nothing left of such a loop (card #3695).
///
/// # Safety
/// The bytes are mapped to be written, and no reference of Rust says that
/// nobody else writes them.
pub(crate) unsafe fn touch(at: *mut u8, len: usize) {
    for page in (0..len).step_by(4096) {
        // SAFETY: the caller's promise. A locked OR of 0 loses no store of
        // another CPU.
        unsafe {
            std::arch::asm!(
                "lock or byte ptr [{at}], 0",
                at = in(reg) at.add(page),
                options(nostack),
            );
        }
    }
}

impl Drop for WarmView {
    fn drop(&mut self) {
        // SAFETY: the view that `Warmer::start` mapped, used by nothing else.
        unsafe { libc::munmap(self.at.cast(), self.mapping.len) };
    }
}

impl Warmer {
    fn start(mapping: &Arc<Mapping>, part_shift: u32, ahead: usize, next: usize) -> Option<Self> {
        if 1 << part_shift < HUGE_PAGE {
            return None;
        }
        let protection = libc::PROT_READ | libc::PROT_WRITE;
        let view = WarmView {
            at: map_view(mapping.fd, mapping.len, protection, true).ok()?,
            mapping: mapping.clone(),
        };
        // SAFETY: the view is mapped with this length.
        unsafe { keep(view.at, mapping.len) };
        let parts = mapping.len.div_ceil(1 << part_shift);
        // SAFETY: inside the view. No guest runs yet.
        unsafe { make_pages(view.at, mapping.len.min(ahead << part_shift), PATIENCE) };
        let made = Arc::new(AtomicUsize::new(ahead.min(parts)));
        let wanted = Arc::new((Mutex::new((0, false)), Condvar::new()));
        let (asked, count) = (wanted.clone(), made.clone());
        let thread = std::thread::Builder::new()
            .name("code-pages".into())
            .spawn(move || {
                let (lock, changed) = &*asked;
                loop {
                    let part = count.load(Ordering::Relaxed);
                    {
                        let mut wanted = lock.lock().unwrap_or_else(|e| e.into_inner());
                        while !wanted.1 && wanted.0.min(parts) <= part {
                            wanted = changed.wait(wanted).unwrap_or_else(|e| e.into_inner());
                        }
                        if wanted.1 {
                            return;
                        }
                    }
                    view.touch(part << part_shift, (part + 1) << part_shift);
                    count.store(part + 1, Ordering::Release);
                }
            })
            .ok()?;
        Some(Self {
            wanted,
            made,
            ahead: ahead.min(next),
            thread: Some(thread),
        })
    }

    /// A CPU took the part `part`: those after it are wanted soon.
    fn took(&self, part: usize) {
        let (lock, changed) = &*self.wanted;
        // The thread holds the lock only to look at the count.
        let mut wanted = lock.lock().unwrap_or_else(|e| e.into_inner());
        wanted.0 = wanted.0.max(part + 1 + self.ahead);
        changed.notify_one();
    }
}

impl Drop for Warmer {
    fn drop(&mut self) {
        let (lock, changed) = &*self.wanted;
        lock.lock().unwrap_or_else(|e| e.into_inner()).1 = true;
        changed.notify_one();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Pool {
    /// The bytes of the region.
    pub fn size(&self) -> usize {
        self.mapping.len
    }

    /// The count of parts.
    pub fn parts(&self) -> usize {
        self.generations.len()
    }

    fn free(&self) -> MutexGuard<'_, VecDeque<usize>> {
        self.free.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The parts that a view can take now.
    pub fn free_parts(&self) -> usize {
        self.free().len()
    }

    fn take(&self) -> Option<usize> {
        let part = self.free().pop_front()?;
        if let Some(warmer) = &self.warmer {
            warmer.took(part);
        }
        Some(part)
    }

    /// The parts whose pages are made ahead of the CPUs, counted from the
    /// first. `None`: nothing makes them.
    pub fn warm_parts(&self) -> Option<usize> {
        let warmer = self.warmer.as_ref()?;
        Some(warmer.made.load(Ordering::Acquire))
    }

    /// Where the code of the part `part` starts and ends.
    fn bounds(&self, part: usize) -> (usize, usize) {
        let start = (part << self.part_shift).max(self.floor);
        let end = ((part + 1) << self.part_shift).min(self.mapping.len);
        (start, end)
    }

    /// The part that holds `address`, a byte of the executable view after the
    /// floor. `None`: another address.
    pub fn part_of(&self, address: u64) -> Option<usize> {
        let offset = usize::try_from(address.checked_sub(self.mapping.exec as u64)?).ok()?;
        (self.floor..self.mapping.len)
            .contains(&offset)
            .then_some(offset >> self.part_shift)
    }

    /// The generation of the code at `address`, as `Region::generation_of`.
    pub fn generation_of(&self, address: u64) -> Option<u64> {
        self.part_of(address)
            .map(|part| self.generations[part].load(Ordering::Acquire))
    }

    /// `Region::patch` for a jump of any part, which other CPUs may run and
    /// read at the same time.
    ///
    /// # Safety
    /// The four bytes at `address` are the displacement of a jump, inside
    /// eight aligned bytes. Its part is not given back (`give`) before the
    /// call is over.
    pub unsafe fn patch(&self, address: u64, displacement: i32) {
        self.mapping.patch(
            address.wrapping_sub(self.mapping.exec as u64) as usize,
            displacement,
        );
    }

    /// `Region::displacement`.
    pub fn displacement(&self, address: u64) -> i32 {
        self.mapping
            .displacement(address.wrapping_sub(self.mapping.exec as u64) as usize)
    }

    /// The code of the part `part` is of an older generation from now on. Its
    /// bytes stay: a CPU can still run them.
    pub fn drop_code(&self, part: usize) {
        self.generations[part].store(new_generation(), Ordering::SeqCst);
    }

    /// Give back the part `part`, which `drop_code` dropped, for new code.
    /// `poison`: write `int3` over all of it first, so that a CPU that still
    /// runs the old code dies there, for tests.
    ///
    /// # Safety
    /// No CPU runs code of the part or holds an address in it, and no view
    /// writes into it.
    pub unsafe fn give(&self, part: usize, poison: bool) {
        if poison {
            let (start, end) = self.bounds(part);
            // SAFETY: the bytes are inside the writable view, and nobody else
            // uses them (the caller's promise).
            unsafe { std::ptr::write_bytes(self.mapping.write.add(start), 0xcc, end - start) };
        }
        self.used[part].store(true, Ordering::Relaxed);
        self.free().push_back(part);
    }

    /// Drop all code: every part is free again, under a new generation.
    ///
    /// # Safety
    /// No CPU runs code of the pool or holds an address in it, and each view
    /// is renewed (`Region::renew`) before it is used again.
    pub unsafe fn empty(&self) {
        let mut free = self.free();
        let untouched: Vec<usize> = free.drain(..).collect();
        for part in 0..self.parts() {
            if !untouched.contains(&part) {
                self.used[part].store(true, Ordering::Relaxed);
            }
            self.drop_code(part);
        }
        free.extend(0..self.parts());
    }

    /// A view for one more CPU, with no part yet.
    pub fn view(self: &Arc<Self>) -> Region {
        let mut region = Region {
            write: self.mapping.write,
            exec: self.mapping.exec,
            len: self.mapping.len,
            mapping: self.mapping.clone(),
            floor: self.floor,
            parts: vec![Part::default(); self.parts()].into(),
            generations: self.generations.clone(),
            part_shift: self.part_shift,
            current: 0,
            open: false,
            closed: Vec::new(),
            pool: Some(self.clone()),
        };
        region.renew();
        region
    }
}

pub struct Region {
    mapping: Arc<Mapping>,
    write: *mut u8,
    exec: *mut u8,
    len: usize,
    /// The first byte after the code that lives for the whole region.
    floor: usize,
    /// The parts, each of `1 << part_shift` bytes. The first one begins
    /// after the floor, and the last one ends at `len`.
    parts: Box<[Part]>,
    /// The generation of the code in each part: of this region, or of the
    /// pool, whose views all read it.
    generations: Arc<[AtomicU64]>,
    part_shift: u32,
    /// The part that code is written into.
    current: usize,
    /// A view of a pool took `current`, and the parts that it took and left
    /// since `take_closed`.
    open: bool,
    closed: Vec<usize>,
    /// The pool that this region is a view of.
    pool: Option<Arc<Pool>>,
}

impl Region {
    /// A region of `len` bytes, rounded up to whole pages.
    pub fn new(len: usize) -> io::Result<Self> {
        Self::with_parts(len, FEWEST_PARTS)
    }

    /// `new` with at least `fewest` parts.
    pub fn with_parts(len: usize, fewest: usize) -> io::Result<Self> {
        Self::map(len, fewest, true)
    }

    /// `with_parts` for a region that CPUs share (`share`): no write into it
    /// makes a huge page.
    pub fn to_share(len: usize, fewest: usize) -> io::Result<Self> {
        Self::map(len, fewest, false)
    }

    fn map(len: usize, fewest: usize, huge_writes: bool) -> io::Result<Self> {
        let page = 4096;
        let len = len.div_ceil(page).max(1) * page;
        let name = c"vmlab-hv-jit";
        // SAFETY: the name is a valid C string, and the call has no other
        // input.
        let mut fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC | MFD_EXEC) };
        if fd < 0 && io::Error::last_os_error().raw_os_error() == Some(libc::EINVAL) {
            // SAFETY: as above.
            fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
        }
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let close = |error: io::Error| {
            // SAFETY: `fd` is the descriptor made above, and nothing else
            // holds it.
            unsafe { libc::close(fd) };
            Err(error)
        };
        // SAFETY: `fd` is a memfd that this function owns.
        if unsafe { libc::ftruncate(fd, len as libc::off_t) } != 0 {
            return close(io::Error::last_os_error());
        }
        let write = match map_view(fd, len, libc::PROT_READ | libc::PROT_WRITE, huge_writes) {
            Ok(address) => address,
            Err(error) => return close(error),
        };
        let exec = match map_view(fd, len, libc::PROT_READ | libc::PROT_EXEC, true) {
            Ok(address) => address,
            Err(error) => {
                // SAFETY: the mapping made just above, used by nothing.
                unsafe { libc::munmap(write.cast(), len) };
                return close(error);
            }
        };
        let part_shift = (len / fewest).clamp(1, PART_BYTES).ilog2();
        let parts = len.div_ceil(1 << part_shift);
        let mapping = Arc::new(Mapping {
            fd,
            write,
            exec,
            len,
        });
        let mut region = Self {
            mapping,
            write,
            exec,
            len,
            floor: 0,
            parts: vec![Part::default(); parts].into(),
            generations: (0..parts).map(|_| AtomicU64::new(0)).collect(),
            part_shift,
            current: 0,
            open: false,
            closed: Vec::new(),
            pool: None,
        };
        region.split();
        Ok(region)
    }

    /// Cut the code after the floor into its parts, each empty and of a
    /// new generation.
    fn split(&mut self) {
        for (index, part) in self.parts.iter_mut().enumerate() {
            let start = (index << self.part_shift).max(self.floor);
            *part = Part { start, end: start };
            self.generations[index].store(new_generation(), Ordering::Relaxed);
        }
        self.current = 0;
    }

    /// The bytes of the region.
    pub fn size(&self) -> usize {
        self.len
    }

    /// The count of parts.
    pub fn parts(&self) -> usize {
        self.parts.len()
    }

    /// The first byte after the part `index`.
    fn part_end(&self, index: usize) -> usize {
        self.parts
            .get(index + 1)
            .map_or(self.len, |part| part.start)
    }

    /// The part that holds the byte at `offset` of the region, after the
    /// floor.
    #[inline]
    fn part_at(&self, offset: usize) -> Option<usize> {
        if offset < self.floor || offset >= self.len {
            return None;
        }
        Some(offset >> self.part_shift)
    }

    /// The part that holds `address`, a byte of the executable view after
    /// the floor. `None`: another address.
    #[inline]
    pub fn part_of(&self, address: u64) -> Option<usize> {
        let offset = usize::try_from(address.checked_sub(self.exec as u64)?).ok()?;
        self.part_at(offset)
    }

    /// The first byte of the executable view.
    #[inline]
    pub fn start(&self) -> u64 {
        self.exec as u64
    }

    /// The generation of the code in each part.
    pub fn part_generations(&self) -> Vec<u64> {
        self.generations
            .iter()
            .map(|generation| generation.load(Ordering::Acquire))
            .collect()
    }

    /// The generation of the code written now: that of the part it goes
    /// into.
    #[inline]
    pub fn generation(&self) -> u64 {
        self.generations[self.current].load(Ordering::Relaxed)
    }

    /// The generation of the code at `address`, a byte of the executable
    /// view after the floor. `None`: another address.
    #[inline]
    pub fn generation_of(&self, address: u64) -> Option<u64> {
        self.part_of(address)
            .map(|index| self.generations[index].load(Ordering::Acquire))
    }

    /// The bytes in use.
    pub fn used(&self) -> usize {
        self.floor
            + self
                .parts
                .iter()
                .map(|part| part.end - part.start)
                .sum::<usize>()
    }

    /// The address at which the next code of `len` bytes runs, when it fits
    /// into the current part.
    pub fn next(&self, len: usize) -> Option<u64> {
        let start = self.parts[self.current].end.next_multiple_of(16);
        (start + len <= self.part_end(self.current)).then(|| self.exec as u64 + start as u64)
    }

    /// Make this region, whose floor is sealed and which holds no code after
    /// it, the pool of more than one CPU. The huge pages of its first
    /// `ahead` parts are made now, and a thread keeps as many ahead of the
    /// CPUs.
    pub fn share(self, ahead: usize) -> Arc<Pool> {
        self.share_with(ahead, 0)
    }

    /// [`Self::share`], and the huge pages of the first `reserve` bytes are
    /// made now too.
    pub fn share_with(self, ahead: usize, reserve: usize) -> Arc<Pool> {
        let first = ahead.max(reserve >> self.part_shift);
        let warmer = Warmer::start(&self.mapping, self.part_shift, first, ahead);
        Arc::new(Pool {
            mapping: self.mapping.clone(),
            floor: self.floor,
            part_shift: self.part_shift,
            generations: self.generations.clone(),
            free: Mutex::new((0..self.parts.len()).collect()),
            used: (0..self.parts.len())
                .map(|_| AtomicBool::new(false))
                .collect(),
            warmer,
        })
    }

    /// Whether this is a view of a pool.
    pub fn is_shared(&self) -> bool {
        self.pool.is_some()
    }

    /// The pool that this is a view of.
    pub fn pool(&self) -> Option<&Pool> {
        self.pool.as_deref()
    }

    /// Whether a part can hold `len` bytes of code.
    pub fn holds(&self, len: usize) -> bool {
        len <= 1 << self.part_shift
    }

    /// Start a view again after its pool was emptied: it has no part.
    pub fn renew(&mut self) {
        for (index, part) in self.parts.iter_mut().enumerate() {
            let start = (index << self.part_shift).max(self.floor);
            *part = Part { start, end: start };
        }
        self.closed.clear();
        self.leave_part();
    }

    /// A view with no part: there is no room in the one that `current` names,
    /// which another view may take.
    fn leave_part(&mut self) {
        self.open = false;
        self.parts[self.current].end = self.part_end(self.current);
    }

    /// Go on to a free part of the pool. The one before is closed
    /// (`take_closed`). `false`: there is none.
    pub fn take(&mut self) -> bool {
        let Some(part) = self.pool.as_ref().and_then(|pool| pool.take()) else {
            return false;
        };
        self.close();
        self.current = part;
        self.open = true;
        self.parts[part].end = self.parts[part].start;
        true
    }

    /// Write no more code into the part of now of this view: the next code
    /// goes into another one.
    pub fn close(&mut self) {
        if self.open {
            self.closed.push(self.current);
            self.leave_part();
        }
    }

    /// The part of the pool that this view writes into.
    pub fn open_part(&self) -> Option<usize> {
        self.open.then_some(self.current)
    }

    /// The parts that this view closed since the last call, in their order.
    pub fn take_closed(&mut self) -> Vec<usize> {
        std::mem::take(&mut self.closed)
    }

    /// Whether the part that code is written into held other code before,
    /// which a CPU may have read ahead.
    pub fn reused(&self) -> bool {
        self.pool
            .as_ref()
            .is_some_and(|pool| pool.used[self.current].load(Ordering::Relaxed))
    }

    /// Drop every block of the region: the code after the floor is of an
    /// older generation from now on.
    pub fn reset(&mut self) {
        self.split();
    }

    /// Go on to the next part, and drop the code in it (H13c, card J11):
    /// the index of that part, when it held code. Every other part keeps its
    /// code.
    pub fn advance(&mut self) -> Option<usize> {
        self.current = (self.current + 1) % self.parts.len();
        let part = &mut self.parts[self.current];
        let held = part.end > part.start;
        part.end = part.start;
        self.generations[self.current].store(new_generation(), Ordering::Relaxed);
        held.then_some(self.current)
    }

    /// Copy `code` to `address`, which `next` gave for its length, and take
    /// its bytes.
    ///
    /// # Panics
    /// When `address` is not what `next` gives for that length.
    pub fn put(&mut self, address: u64, code: &[u8]) {
        assert_eq!(
            self.next(code.len()),
            Some(address),
            "the place of the code"
        );
        let offset = (address - self.exec as u64) as usize;
        // SAFETY: `next` checked that the bytes are inside the writable
        // view, and no executable code of the current generation is there:
        // the bump pointer only moves forward inside a generation of a
        // part.
        unsafe {
            std::ptr::copy_nonoverlapping(code.as_ptr(), self.write.add(offset), code.len());
        }
        self.parts[self.current].end = offset + code.len();
    }

    /// Write the displacement of a jump over the four bytes at `address`: a
    /// jump that is linked or unlinked (DESIGN.md H5). It is one store. When
    /// the bytes are inside eight aligned bytes (`asm::inside_eight`), a CPU
    /// that runs the jump meanwhile takes the old way or the new one (card
    /// #3130; AMD64 Architecture Programmer's Manual, volume 2, section
    /// 7.6.1). A region of one CPU is written by the thread that runs its
    /// code, and never while that code runs. The jumps of a pool are written
    /// by `Pool::patch`.
    ///
    /// # Panics
    /// When the bytes are not inside the code in use of one part.
    pub fn patch(&mut self, address: u64, displacement: i32) {
        let start = self.exec as u64;
        let offset = address.wrapping_sub(start) as usize;
        let inside = self.part_at(offset).is_some_and(|index| {
            let part = &self.parts[index];
            (part.start..=part.end).contains(&offset) && offset + 4 <= part.end
        });
        assert!(inside, "a patch outside the code in use");
        self.mapping.patch(offset, displacement);
    }

    /// The displacement of a jump whose code is in the region: the four
    /// bytes at `address`, as `patch` writes them.
    ///
    /// # Panics
    /// When the bytes are not inside the region.
    #[inline]
    pub fn displacement(&self, address: u64) -> i32 {
        self.mapping
            .displacement(address.wrapping_sub(self.exec as u64) as usize)
    }

    /// Keep the code so far for the whole life of the region: the
    /// trampoline. The rest is cut into its parts.
    pub fn seal_floor(&mut self) {
        self.floor = self.parts[self.current].end.next_multiple_of(64);
        assert!(self.floor < 1 << self.part_shift);
        self.split();
    }

    /// Whether `address` is inside the executable view.
    #[inline]
    pub fn contains(&self, address: u64) -> bool {
        let start = self.exec as u64;
        (start..start + self.len as u64).contains(&address)
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: the two mappings and the descriptor of `Region::new`.
        // Nothing runs in them any more: every `Jit` with a region of them
        // is gone.
        unsafe {
            libc::munmap(self.write.cast(), self.len);
            libc::munmap(self.exec.cast(), self.len);
            libc::close(self.fd);
        }
    }
}

// SAFETY: the region is plain memory that one owner writes. It moves with
// the CPU that owns it to the thread that runs that CPU.
unsafe impl Send for Region {}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// macos-m1 card #3145, W1: each CPU writes into parts of its own, and
    /// code of all of them is there until the pool is emptied.
    #[test]
    fn the_views_of_a_pool_write_into_parts_of_their_own() {
        let mut region = Region::with_parts(1 << 20, 16).expect("a memfd region");
        let floor = region.next(64).expect("room");
        region.put(floor, &[0xc3; 64]);
        region.seal_floor();
        let pool = region.share(0);
        let mut views: Vec<_> = (0..4).map(|_| pool.view()).collect();
        let fill = |views: &mut Vec<Region>| {
            let mut blocks = Vec::new();
            std::thread::scope(|scope| {
                let threads: Vec<_> = views
                    .iter_mut()
                    .enumerate()
                    .map(|(id, view)| {
                        scope.spawn(move || {
                            assert!(view.next(1).is_none(), "a view starts with no part");
                            let mut own = Vec::new();
                            loop {
                                let Some(at) = view.next(1000) else {
                                    if view.take() {
                                        continue;
                                    }
                                    return own;
                                };
                                view.put(at, &[id as u8 + 1; 1000]);
                                own.push((at, id as u8 + 1));
                            }
                        })
                    })
                    .collect();
                for thread in threads {
                    blocks.extend(thread.join().unwrap());
                }
            });
            blocks
        };
        let blocks = fill(&mut views);
        assert!(blocks.len() > 900, "{} blocks", blocks.len());
        assert_eq!(pool.free_parts(), 0);
        let before: Vec<_> = blocks
            .iter()
            .map(|(at, _)| views[0].generation_of(*at))
            .collect();
        for ((at, id), generation) in blocks.iter().zip(&before) {
            // SAFETY: the bytes are inside the readable executable view.
            let code = unsafe { std::slice::from_raw_parts(*at as *const u8, 1000) };
            assert!(code.iter().all(|byte| byte == id));
            for view in &views {
                assert_eq!(view.generation_of(*at), *generation);
            }
        }
        // SAFETY: no code runs, and each view is renewed.
        unsafe { pool.empty() };
        for view in &mut views {
            view.renew();
            for ((at, _), generation) in blocks.iter().zip(&before) {
                assert_ne!(view.generation_of(*at), *generation);
            }
        }
        assert_eq!(fill(&mut views).len(), blocks.len());
        // SAFETY: the floor is inside the view. It stays.
        assert_eq!(unsafe { *(floor as *const u8) }, 0xc3);
    }

    /// macos-m1 card #3146, D1: a part that is dropped has a new generation in
    /// every view, and its bytes stay until it is given back. The other parts
    /// keep theirs.
    #[test]
    fn a_dropped_part_of_a_pool_is_free_when_it_is_given_back() {
        let mut region = Region::with_parts(64 << 10, 16).expect("a memfd region");
        let floor = region.next(64).expect("room");
        region.put(floor, &[0xc3; 64]);
        region.seal_floor();
        let pool = region.share(0);
        let (mut first, mut second) = (pool.view(), pool.view());
        assert_eq!((first.open_part(), first.take_closed()), (None, vec![]));
        let mut blocks = Vec::new();
        while pool.free_parts() > 0 {
            assert!(first.take());
            assert!(!first.reused());
            let at = first.next(1000).expect("room");
            first.put(at, &[0x90; 1000]);
            blocks.push((at, first.generation_of(at)));
        }
        assert_eq!(first.take_closed(), (0..15).collect::<Vec<_>>());
        assert_eq!(first.open_part(), Some(15));
        assert!(!first.take() && !second.take());
        assert_eq!(first.open_part(), Some(15), "it keeps the part it has");
        pool.drop_code(3);
        let byte = |at: u64| {
            // SAFETY: the byte is inside the readable executable view.
            unsafe { std::ptr::read_volatile(at as *const u8) }
        };
        for view in [&first, &second] {
            for (part, (at, generation)) in blocks.iter().enumerate() {
                assert_eq!(view.generation_of(*at) == *generation, part != 3);
                assert_eq!(byte(*at), 0x90);
            }
        }
        assert!(!second.take(), "dropped and not given back");
        // SAFETY: no code runs.
        unsafe { pool.give(3, true) };
        assert_eq!(byte(blocks[3].0), 0xcc);
        assert_eq!([byte(blocks[2].0), byte(blocks[4].0)], [0x90; 2]);
        assert!(second.take() && second.reused());
        assert_eq!(second.next(1000), Some(blocks[3].0));
        second.close();
        assert_eq!((second.next(1), second.take_closed()), (None, vec![3]));
    }

    #[test]
    fn the_views_alias_and_a_reset_moves_the_generation() {
        let mut region = Region::new(8192).expect("a memfd region");
        let at = region.next(4).expect("room");
        region.put(at, &[1, 2, 3, 4]);
        // SAFETY: `at` is inside the readable executable view.
        let read = unsafe { std::slice::from_raw_parts(at as *const u8, 4) };
        assert_eq!(read, [1, 2, 3, 4]);
        region.seal_floor();
        let generation = region.generation();
        assert!(region.next(8192).is_none());
        let next = region.next(16).expect("room");
        region.put(next, &[0; 16]);
        region.reset();
        assert_ne!(region.generation(), generation);
        assert_eq!(region.next(16), Some(next));
    }

    /// The flags of the mapping of `len` bytes at `view`.
    fn flags(view: *mut u8, len: usize) -> String {
        let maps = std::fs::read_to_string("/proc/self/smaps").expect("the maps of the process");
        let head = format!("{:x}-{:x} ", view as usize, view as usize + len);
        let (_, entry) = maps.split_once(&head).expect("the view has its own entry");
        let flags = entry.lines().find(|line| line.starts_with("VmFlags:"));
        flags.expect("the flags of the view").to_owned()
    }

    /// Built with optimization (`Cargo.toml`): without it this test passed while
    /// the thread of a release build made nothing (card #3695).
    ///
    /// macos-m1 card #3655: a CPU that wrote first into a huge page made it,
    /// and stood for as long as the host needed to find one.
    #[test]
    fn a_thread_makes_the_huge_pages_of_a_pool_ahead_of_the_cpus() {
        let region = Region::to_share(8 * PART_BYTES, 8).expect("a memfd region");
        let pool = region.share(2);
        let hugepage = |view| flags(view, pool.mapping.len).contains(" hg");
        assert!(!hugepage(pool.mapping.write), "a CPU makes huge pages");
        assert!(hugepage(pool.mapping.exec), "the code runs in small pages");
        let given = || {
            // SAFETY: a zeroed `stat` is a valid value, and the descriptor is
            // that of the pool.
            let mut stat: libc::stat = unsafe { std::mem::zeroed() };
            // SAFETY: as above.
            assert_eq!(unsafe { libc::fstat(pool.mapping.fd, &mut stat) }, 0);
            stat.st_blocks as usize * 512 / PART_BYTES
        };
        assert_eq!((pool.warm_parts(), given()), (Some(2), 2));
        // The CPUs write nothing here: the thread makes the pages.
        let mut view = pool.view();
        for taken in 1..=8 {
            assert!(view.take());
            let made = (taken + 2).min(8);
            let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
            while pool.warm_parts() < Some(made) && std::time::Instant::now() < end {
                std::thread::yield_now();
            }
            assert_eq!((pool.warm_parts(), given()), (Some(made), made));
        }
    }

    /// Whether this account may lock what these tests lock. Many hosts allow
    /// 8 MiB for each account, and there [`keep`] does nothing.
    pub(crate) fn may_lock() -> bool {
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: the argument is a live struct of the right type.
        let asked = unsafe { libc::getrlimit(libc::RLIMIT_MEMLOCK, &mut limit) };
        let may = asked == 0 && limit.rlim_cur >= 1 << 30;
        if !may {
            eprintln!("SKIP: the limit of locked memory is {}", limit.rlim_cur);
        }
        may
    }

    /// Card #3695: the host swapped the code out, and the huge pages came back
    /// as small ones. One locked mapping of the file is enough.
    #[test]
    fn the_host_does_not_swap_the_code_of_a_shared_pool_out() {
        if !may_lock() {
            return;
        }
        let region = Region::to_share(8 * PART_BYTES, 8).expect("a memfd region");
        let pool = region.share(2);
        // SAFETY: a zeroed `stat` is a valid value, and the descriptor is that
        // of the pool.
        let mut stat: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: as above.
        assert_eq!(unsafe { libc::fstat(pool.mapping.fd, &mut stat) }, 0);
        let maps = std::fs::read_to_string("/proc/self/smaps").expect("the maps of the process");
        let mut inside = false;
        let locked = maps.lines().filter(|line| {
            let words: Vec<_> = line.split_ascii_whitespace().collect();
            if words.len() >= 5 && words[0].contains('-') {
                inside = words[4] == stat.st_ino.to_string();
            }
            inside && line.starts_with("VmFlags:") && line.contains(" lo")
        });
        assert_eq!(locked.count(), 1);
    }

    #[test]
    fn both_views_of_a_large_region_ask_for_huge_pages() {
        // Not a whole count of huge pages, as a caller may ask for.
        let region = Region::new(2 * HUGE_PAGE + 4096).expect("a memfd region");
        let maps = std::fs::read_to_string("/proc/self/smaps").expect("the maps of the process");
        for view in [region.write, region.exec] {
            assert_eq!(view as usize % HUGE_PAGE, 0);
            let head = format!("{:x}-{:x} ", view as usize, view as usize + region.len);
            let entry = maps
                .split_once(&head)
                .expect("the view has its own entry")
                .1;
            let flags = entry.lines().find(|line| line.starts_with("VmFlags:"));
            assert!(
                flags
                    .expect("the flags")
                    .split(' ')
                    .any(|flag| flag == "hg")
            );
        }
    }

    #[test]
    fn a_full_part_drops_only_the_part_written_longest_ago() {
        let mut region = Region::new(4 * 4096 + 64).expect("a memfd region");
        let at = region.next(64).expect("room");
        region.put(at, &[0xc3; 64]);
        region.seal_floor();
        // One block of 1 KiB in each part, the first one twice.
        let mut blocks = Vec::new();
        for _ in 0..region.parts() {
            let at = region.next(1024).expect("room in the part");
            region.put(at, &[0x90; 1024]);
            blocks.push((at, region.generation()));
            assert!(region.next(5000).is_none(), "more than is left of the part");
            while region.next(1024).is_some() {
                let at = region.next(1024).expect("room");
                region.put(at, &[0x90; 1024]);
            }
            let dropped = region.advance();
            assert_eq!(dropped.is_some(), blocks.len() == region.parts());
        }
        // The region wrote into every part and is back in the first one,
        // whose code it dropped. The others keep theirs.
        let (first, generation) = blocks[0];
        assert_ne!(region.generation_of(first), Some(generation));
        assert_eq!(region.next(1024), Some(first));
        for (at, generation) in &blocks[1..] {
            assert_eq!(region.generation_of(*at), Some(*generation));
            region.patch(*at, 0);
        }
        // The trampoline is of no part.
        assert_eq!(region.generation_of(at), None);
    }
}
