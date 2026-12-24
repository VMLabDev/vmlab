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
//! The CPUs of a machine can share one region (macos-m1 card #3145): each has
//! a `Region` of its own that is a view of the same mappings, and writes into
//! parts that it took from the `Pool` and that no other view writes. The code
//! of the whole pool is of one generation. It goes all at once, while no CPU
//! runs any of it (`Pool::empty`), and each view then starts again
//! (`Region::renew`).
//!
//! Sources read: the Linux man pages of `memfd_create(2)`, `mmap(2)`,
//! `madvise(2)` and `ftruncate(2)`.

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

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
const HUGE_PAGE: usize = 2 << 20;

/// Map the first `len` bytes of `fd` at an address that the kernel picks. A
/// view of a huge page or more is aligned to one and asks for huge pages.
fn map_view(fd: libc::c_int, len: usize, protection: libc::c_int) -> io::Result<*mut u8> {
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
            libc::madvise(view, len, libc::MADV_HUGEPAGE);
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
    /// The generation of its code.
    generation: u64,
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

/// The parts of a region that more than one CPU writes code into.
pub struct Pool {
    mapping: Arc<Mapping>,
    floor: usize,
    parts: usize,
    part_shift: u32,
    /// The first part that no view took.
    next: AtomicUsize,
    /// The generation of all code of the pool.
    generation: AtomicU64,
}

impl Pool {
    /// The bytes of the region.
    pub fn size(&self) -> usize {
        self.mapping.len
    }

    /// The generation of the code in it now.
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    /// The parts that were taken since it was emptied.
    pub fn taken(&self) -> usize {
        self.next.load(Ordering::Relaxed).min(self.parts)
    }

    fn take(&self) -> Option<usize> {
        self.next
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |next| {
                (next < self.parts).then_some(next + 1)
            })
            .ok()
    }

    /// Drop all code: every part is free again, under a new generation.
    ///
    /// # Safety
    /// No CPU runs code of the pool or holds an address in it, and each view
    /// is renewed (`Region::renew`) before it is used again.
    pub unsafe fn empty(&self) {
        self.generation.store(new_generation(), Ordering::SeqCst);
        self.next.store(0, Ordering::SeqCst);
    }

    /// A view for one more CPU, with no part yet.
    pub fn view(self: &Arc<Self>) -> Region {
        let mut region = Region {
            write: self.mapping.write,
            exec: self.mapping.exec,
            len: self.mapping.len,
            mapping: self.mapping.clone(),
            floor: self.floor,
            parts: vec![Part::default(); self.parts].into(),
            part_shift: self.part_shift,
            current: 0,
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
    part_shift: u32,
    /// The part that code is written into.
    current: usize,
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
        let write = match map_view(fd, len, libc::PROT_READ | libc::PROT_WRITE) {
            Ok(address) => address,
            Err(error) => return close(error),
        };
        let exec = match map_view(fd, len, libc::PROT_READ | libc::PROT_EXEC) {
            Ok(address) => address,
            Err(error) => {
                // SAFETY: the mapping made just above, used by nothing.
                unsafe { libc::munmap(write.cast(), len) };
                return close(error);
            }
        };
        let part_shift = (len / fewest).clamp(1, PART_BYTES).ilog2();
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
            parts: vec![Part::default(); len.div_ceil(1 << part_shift)].into(),
            part_shift,
            current: 0,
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
            *part = Part {
                start,
                end: start,
                generation: new_generation(),
            };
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

    /// The generation of the code written now: that of the part it goes
    /// into.
    #[inline]
    pub fn generation(&self) -> u64 {
        self.parts[self.current].generation
    }

    /// The generation of the code at `address`, a byte of the executable
    /// view after the floor. `None`: another address.
    #[inline]
    pub fn generation_of(&self, address: u64) -> Option<u64> {
        self.part_of(address)
            .map(|index| self.parts[index].generation)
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
    /// it, the pool of more than one CPU.
    pub fn share(self) -> Arc<Pool> {
        Arc::new(Pool {
            mapping: self.mapping.clone(),
            floor: self.floor,
            parts: self.parts.len(),
            part_shift: self.part_shift,
            next: AtomicUsize::new(0),
            generation: AtomicU64::new(new_generation()),
        })
    }

    /// Whether this is a view of a pool.
    pub fn is_shared(&self) -> bool {
        self.pool.is_some()
    }

    /// Whether a part can hold `len` bytes of code.
    pub fn holds(&self, len: usize) -> bool {
        len <= 1 << self.part_shift
    }

    /// Start a view again after its pool was emptied: it has no part, and the
    /// code of before is of an older generation.
    pub fn renew(&mut self) {
        let Some(pool) = &self.pool else {
            return;
        };
        let generation = pool.generation();
        for (index, part) in self.parts.iter_mut().enumerate() {
            let start = (index << self.part_shift).max(self.floor);
            *part = Part {
                start,
                end: start,
                generation,
            };
        }
        // No room in the first part, which another view may take.
        self.current = 0;
        self.parts[0].end = self.part_end(0);
    }

    /// Go on to a part of the pool that no view took. `false`: there is none.
    pub fn take(&mut self) -> bool {
        let Some(part) = self.pool.as_ref().and_then(|pool| pool.take()) else {
            return false;
        };
        self.current = part;
        self.parts[part].end = self.parts[part].start;
        true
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
        part.generation = new_generation();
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
    /// 7.6.1). Today only the thread that runs the code of the region
    /// writes it, and never while that code runs.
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
        // SAFETY: the bytes are inside the writable view (checked above),
        // which only the owner writes. An `asm!`, because the place is not
        // always at a multiple of 4, and Rust has no other store of four
        // bytes there that is sure to be one instruction.
        unsafe {
            std::arch::asm!(
                "mov dword ptr [{at}], {displacement:e}",
                at = in(reg) self.write.add(offset),
                displacement = in(reg) displacement,
                options(nostack, preserves_flags),
            );
        }
    }

    /// The displacement of a jump whose code is in the region: the four
    /// bytes at `address`, as `patch` writes them.
    ///
    /// # Panics
    /// When the bytes are not inside the region.
    #[inline]
    pub fn displacement(&self, address: u64) -> i32 {
        let offset = address.wrapping_sub(self.exec as u64) as usize;
        assert!(offset < self.len && self.len - offset >= 4);
        let mut bytes = [0; 4];
        // SAFETY: the bytes are inside the writable view (checked above),
        // which only the owner writes, and it does not write now.
        unsafe {
            std::ptr::copy_nonoverlapping(self.write.add(offset), bytes.as_mut_ptr(), bytes.len());
        }
        i32::from_le_bytes(bytes)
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
mod tests {
    use super::*;

    /// macos-m1 card #3145, W1: each CPU writes into parts of its own, and
    /// code of all of them is there until the pool is emptied.
    #[test]
    fn the_views_of_a_pool_write_into_parts_of_their_own() {
        let mut region = Region::with_parts(1 << 20, 16).expect("a memfd region");
        let floor = region.next(64).expect("room");
        region.put(floor, &[0xc3; 64]);
        region.seal_floor();
        let pool = region.share();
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
        assert_eq!(pool.taken(), 16);
        for (at, id) in &blocks {
            // SAFETY: the bytes are inside the readable executable view.
            let code = unsafe { std::slice::from_raw_parts(*at as *const u8, 1000) };
            assert!(code.iter().all(|byte| byte == id));
            for view in &views {
                assert_eq!(view.generation_of(*at), Some(pool.generation()));
            }
        }
        let before = pool.generation();
        // SAFETY: no code runs, and each view is renewed.
        unsafe { pool.empty() };
        for view in &mut views {
            view.renew();
            assert_eq!(view.generation_of(blocks[0].0), Some(pool.generation()));
        }
        assert_ne!(pool.generation(), before);
        assert_eq!(fill(&mut views).len(), blocks.len());
        // SAFETY: the floor is inside the view. It stays.
        assert_eq!(unsafe { *(floor as *const u8) }, 0xc3);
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
