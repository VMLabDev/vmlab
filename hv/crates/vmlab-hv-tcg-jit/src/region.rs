//! The code region (DESIGN.md H13b to H13d, Q3): one `memfd` mapped twice,
//! a view that is readable and writable where the emitter writes, and a
//! view that is readable and executable where the CPU runs. No page is
//! writable and executable in one mapping.
//!
//! The region is a bump allocator over `PARTS` parts, one after another.
//! When the part that it writes into is full, it goes on to the next one,
//! the part written longest ago, and drops the code in it: the generation
//! of that part moves on, and a block whose code is of an older generation
//! has none (H13c). The code of the other parts stays (card J11).
//!
//! A part is written in windows of `WINDOW` bytes, one after another (card
//! #1222). In a window the hot code of the blocks grows up from its start,
//! and their cold stubs (side exits, slow paths, the stubs of exits that
//! chain) grow down from its end. The window is full where the two meet,
//! and the next code opens the next window. So the hot code of the blocks
//! lies together, a block's stubs stay within a window of its hot code,
//! and are dropped with it, in the same part.
//!
//! Sources read: the Linux man pages of `memfd_create(2)`, `mmap(2)` and
//! `ftruncate(2)`.

use std::io;

/// `MFD_EXEC` of Linux 6.3: the file may be mapped executable also where
/// `vm.memfd_noexec` would refuse it. An older kernel rejects the flag, and
/// the region asks again without it.
const MFD_EXEC: libc::c_uint = 0x10;

/// The generations of every region of the process. A region that a CPU
/// makes after it dropped another can be mapped at the same address, so a
/// generation is never used twice: an entry of the dropped region is then
/// of no region.
static GENERATIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn new_generation() -> u64 {
    GENERATIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// The parts of a region (3e DESIGN.md H13c, card J11). Code is written
/// into one part after another, and a full region drops only the part that
/// it writes into next, the one written longest ago.
pub const PARTS: usize = 4;

/// The bytes of a window of a part (card #1222): the farthest that the
/// stubs of a block are from its hot code. Code that is longer opens a
/// window as long as it needs.
pub const WINDOW: usize = 64 << 10;

pub struct Region {
    fd: libc::c_int,
    write: *mut u8,
    exec: *mut u8,
    len: usize,
    /// The first byte after the code that lives for the whole region.
    floor: usize,
    /// The first byte of each part. The last part ends at `len`.
    starts: [usize; PARTS],
    /// The window of each part that code is written into: its first byte,
    /// the first after the hot code in it, the first of the cold stubs in
    /// it, and the first byte after it.
    opens: [usize; PARTS],
    ends: [usize; PARTS],
    colds: [usize; PARTS],
    limits: [usize; PARTS],
    /// The generation of the code in each part.
    generations: [u64; PARTS],
    /// The part that code is written into.
    current: usize,
}

impl Region {
    /// A region of `len` bytes, rounded up to whole pages.
    pub fn new(len: usize) -> io::Result<Self> {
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
        let map = |protection| {
            // SAFETY: a new shared mapping of the whole file, at an address
            // that the kernel picks. It aliases no Rust object.
            let address = unsafe {
                libc::mmap(
                    std::ptr::null_mut(),
                    len,
                    protection,
                    libc::MAP_SHARED,
                    fd,
                    0,
                )
            };
            if address == libc::MAP_FAILED {
                Err(io::Error::last_os_error())
            } else {
                Ok(address.cast::<u8>())
            }
        };
        let write = match map(libc::PROT_READ | libc::PROT_WRITE) {
            Ok(address) => address,
            Err(error) => return close(error),
        };
        let exec = match map(libc::PROT_READ | libc::PROT_EXEC) {
            Ok(address) => address,
            Err(error) => {
                // SAFETY: the mapping made just above, used by nothing.
                unsafe { libc::munmap(write.cast(), len) };
                return close(error);
            }
        };
        let mut region = Self {
            fd,
            write,
            exec,
            len,
            floor: 0,
            starts: [0; PARTS],
            opens: [0; PARTS],
            ends: [0; PARTS],
            colds: [0; PARTS],
            limits: [0; PARTS],
            generations: [0; PARTS],
            current: 0,
        };
        region.split();
        Ok(region)
    }

    /// Cut the code after the floor into its parts, each empty and of a
    /// new generation. Before `seal_floor` the first part is the whole
    /// region.
    fn split(&mut self) {
        let part = if self.floor == 0 {
            0
        } else {
            ((self.len - self.floor) / PARTS) & !63
        };
        for index in 0..PARTS {
            self.starts[index] = if part == 0 {
                if index == 0 { 0 } else { self.len }
            } else {
                self.floor + index * part
            };
            self.generations[index] = new_generation();
        }
        for index in 0..PARTS {
            self.empty(index);
        }
        self.current = 0;
    }

    /// Drop the code of the part `index`: its first window is empty.
    fn empty(&mut self, index: usize) {
        let start = self.starts[index];
        self.opens[index] = start;
        self.ends[index] = start;
        self.limits[index] = (start + WINDOW).min(self.part_end(index));
        self.colds[index] = self.limits[index];
    }

    /// The first byte after the part `index`.
    fn part_end(&self, index: usize) -> usize {
        if index + 1 < PARTS {
            self.starts[index + 1]
        } else {
            self.len
        }
    }

    /// The part that holds the byte at `offset` of the region, after the
    /// floor.
    fn part_of(&self, offset: usize) -> Option<usize> {
        if offset < self.floor || offset >= self.len {
            return None;
        }
        (0..PARTS).rev().find(|index| self.starts[*index] <= offset)
    }

    /// The generation of the code written now: that of the part it goes
    /// into.
    #[inline]
    pub fn generation(&self) -> u64 {
        self.generations[self.current]
    }

    /// The generation of the code at `address`, a byte of the executable
    /// view after the floor. `None`: another address.
    #[inline]
    pub fn generation_of(&self, address: u64) -> Option<u64> {
        let offset = usize::try_from(address.checked_sub(self.exec as u64)?).ok()?;
        self.part_of(offset).map(|index| self.generations[index])
    }

    /// The bytes in use.
    pub fn used(&self) -> usize {
        self.floor
            + (0..PARTS)
                .map(|index| {
                    let start = self.starts[index].max(self.floor);
                    let gap = self.colds[index] - self.ends[index];
                    self.limits[index].max(start) - start - gap
                })
                .sum::<usize>()
    }

    /// Where the next code goes in the current part: the offset of its hot
    /// code, of its cold stubs, and the end of the window that holds them.
    fn place(&self, hot: usize, cold: usize) -> Option<(usize, usize, usize)> {
        let index = self.current;
        // The hot code from `start`, the stubs below `top`, in the window
        // that ends at `limit`.
        let fits = |start: usize, top: usize, limit: usize| {
            let start = start.next_multiple_of(16);
            let below = top.checked_sub(cold)? & !3;
            (start + hot <= below).then_some((start, below, limit))
        };
        fits(self.ends[index], self.colds[index], self.limits[index]).or_else(|| {
            // The next window, or this one again when it is empty, as long
            // as the code needs.
            let empty =
                self.ends[index] == self.opens[index] && self.colds[index] == self.limits[index];
            let open = if empty {
                self.opens[index]
            } else {
                self.limits[index]
            };
            let needs = (hot + cold + 16).next_multiple_of(WINDOW);
            let limit = (open + needs).min(self.part_end(index));
            fits(open, limit, limit)
        })
    }

    /// The addresses at which the next code runs, when it fits into the
    /// current part: `hot` bytes after the hot code of its window, at a
    /// multiple of 16, and `cold` bytes before the cold stubs of that
    /// window, at a multiple of 4.
    pub fn next(&self, hot: usize, cold: usize) -> Option<(u64, u64)> {
        let (start, below, _) = self.place(hot, cold)?;
        let base = self.exec as u64;
        Some((base + start as u64, base + below as u64))
    }

    /// Drop every block of the region: the code after the floor is of an
    /// older generation from now on.
    pub fn reset(&mut self) {
        self.split();
    }

    /// Go on to the next part, and drop the code in it (H13c, card J11):
    /// the executable addresses that it covers, from the first to the one
    /// after the last, when it held code. Every other part keeps its code.
    pub fn advance(&mut self) -> Option<(u64, u64)> {
        self.current = (self.current + 1) % PARTS;
        let index = self.current;
        let held = self.opens[index] > self.starts[index]
            || self.ends[index] > self.opens[index]
            || self.colds[index] < self.limits[index];
        self.empty(index);
        self.generations[index] = new_generation();
        let base = self.exec as u64;
        held.then(|| {
            (
                base + self.starts[index] as u64,
                base + self.part_end(index) as u64,
            )
        })
    }

    /// Copy `hot` and `cold` to the addresses `at` that `next` gave for
    /// their lengths, and take their bytes.
    ///
    /// # Panics
    /// When `at` is not what `next` gives for those lengths.
    pub fn put(&mut self, at: (u64, u64), hot: &[u8], cold: &[u8]) {
        assert_eq!(
            self.next(hot.len(), cold.len()),
            Some(at),
            "the place of the code"
        );
        let (hot_offset, cold_offset, limit) = self
            .place(hot.len(), cold.len())
            .expect("the place of the code");
        // SAFETY: `next` checked that the bytes are inside the writable
        // view, and no executable code of the current generation is there:
        // the two areas of a window only grow, toward each other, and the
        // windows only go forward, inside a generation of the part.
        unsafe {
            std::ptr::copy_nonoverlapping(hot.as_ptr(), self.write.add(hot_offset), hot.len());
            std::ptr::copy_nonoverlapping(cold.as_ptr(), self.write.add(cold_offset), cold.len());
        }
        let index = self.current;
        if limit != self.limits[index] || hot_offset < self.ends[index] {
            self.opens[index] = hot_offset;
            self.limits[index] = limit;
        }
        self.ends[index] = hot_offset + hot.len();
        self.colds[index] = cold_offset;
    }

    /// Write `bytes` over code of the region at `address`: a jump that is
    /// linked or unlinked (DESIGN.md H5). Only the thread that runs the
    /// code of the region writes it, and never while that code runs.
    ///
    /// # Panics
    /// When the bytes are not inside the code in use of one part.
    pub fn patch(&mut self, address: u64, bytes: &[u8]) {
        let start = self.exec as u64;
        let offset = address.wrapping_sub(start) as usize;
        let inside = self.part_of(offset).is_some_and(|index| {
            // Code of the part, not in the room left of its window.
            let end = offset + bytes.len();
            offset >= self.starts[index]
                && end <= self.limits[index]
                && (end <= self.ends[index] || offset >= self.colds[index])
        });
        assert!(inside, "a patch outside the code in use");
        // SAFETY: the bytes are inside the writable view (checked above),
        // and no code of the region runs while the owner patches it.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), self.write.add(offset), bytes.len());
        }
    }

    /// Keep the code so far for the whole life of the region: the
    /// trampoline. The rest is cut into its parts.
    pub fn seal_floor(&mut self) {
        self.floor = self.ends[self.current].next_multiple_of(64);
        self.split();
    }

    /// Whether `address` is inside the executable view.
    #[inline]
    pub fn contains(&self, address: u64) -> bool {
        let start = self.exec as u64;
        (start..start + self.len as u64).contains(&address)
    }
}

impl Drop for Region {
    fn drop(&mut self) {
        // SAFETY: the two mappings and the descriptor of `new`. Nothing runs
        // in the region once it is dropped: the `Jit` that owns it is gone.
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

    #[test]
    fn the_views_alias_and_a_reset_moves_the_generation() {
        let mut region = Region::new(8192).expect("a memfd region");
        let (at, cold) = region.next(4, 0).expect("room");
        region.put((at, cold), &[1, 2, 3, 4], &[]);
        // SAFETY: `at` is inside the readable executable view.
        let read = unsafe { std::slice::from_raw_parts(at as *const u8, 4) };
        assert_eq!(read, [1, 2, 3, 4]);
        region.seal_floor();
        let generation = region.generation();
        assert!(region.next(8192, 0).is_none());
        let next = region.next(16, 8).expect("room");
        region.put(next, &[0; 16], &[0; 8]);
        region.reset();
        assert_ne!(region.generation(), generation);
        assert_eq!(region.next(16, 8), Some(next));
    }

    #[test]
    fn a_full_part_drops_only_the_part_written_longest_ago() {
        let mut region = Region::new(4 * 4096 + 64).expect("a memfd region");
        let (at, cold) = region.next(64, 0).expect("room");
        region.put((at, cold), &[0xc3; 64], &[]);
        region.seal_floor();
        // One block of 1 KiB in each part, the first one twice.
        let mut blocks = Vec::new();
        for _ in 0..PARTS {
            let at = region.next(1024, 0).expect("room in the part");
            region.put(at, &[0x90; 1024], &[]);
            blocks.push((at.0, region.generation()));
            assert!(region.next(5000, 0).is_none(), "more than is left of the part");
            while let Some(at) = region.next(1024, 0) {
                region.put(at, &[0x90; 1024], &[]);
            }
            let dropped = region.advance();
            assert_eq!(dropped.is_some(), blocks.len() == PARTS);
        }
        // The region wrote into every part and is back in the first one,
        // whose code it dropped. The others keep theirs.
        let (first, generation) = blocks[0];
        assert_ne!(region.generation_of(first), Some(generation));
        assert_eq!(region.next(1024, 0).map(|at| at.0), Some(first));
        for (at, generation) in &blocks[1..] {
            assert_eq!(region.generation_of(*at), Some(*generation));
            region.patch(*at, &[0xcc]);
        }
        // The trampoline is of no part.
        assert_eq!(region.generation_of(at), None);
    }

    #[test]
    fn the_cold_stubs_grow_down_from_the_end_of_the_part() {
        let mut region = Region::new(4 * 4096 + 64).expect("a memfd region");
        let trampoline = region.next(64, 0).expect("room");
        region.put(trampoline, &[0xc3; 64], &[]);
        region.seal_floor();
        let used = region.used();
        // Two blocks: their hot code lies together, their stubs at the end
        // of the part, the first stubs last.
        let first = region.next(20, 10).expect("room");
        region.put(first, &[0x90; 20], &[0xcc; 10]);
        let second = region.next(20, 6).expect("room");
        region.put(second, &[0x90; 20], &[0xcc; 6]);
        assert_eq!(second.0, first.0 + 32, "the hot code at a multiple of 16");
        assert!(first.1 > second.1 && first.1 - first.0 > 4096, "at the end of the part");
        assert_eq!(second.1 % 4, 0);
        assert_eq!(first.1 - second.1, 8, "6 bytes, at a multiple of 4");
        // The hot code with the padding before the second, and the stubs
        // with theirs: 10 and 6 bytes at multiples of 4.
        assert_eq!(region.used(), used + 52 + 20);
        // A stub of a block can be patched, as its hot code can.
        region.patch(first.1 + 1, &[0, 0, 0, 0]);
        region.patch(second.0 + 1, &[0, 0, 0, 0]);
        let generation = region.generation();
        assert_eq!(region.generation_of(second.1), Some(generation));
        // The part is full where the two areas meet.
        let left = (second.1 - (second.0 + 20)) as usize;
        assert!(region.next(left - 12, 12).is_none());
        let fill = region.next(left - 28, 12).expect("the rest of the part");
        region.put(fill, &vec![0x90; left - 28], &[0xcc; 12]);
        // Going on drops the part's stubs with its hot code.
        for _ in 0..PARTS {
            region.advance();
        }
        assert_ne!(region.generation_of(first.1), Some(generation));
        assert_eq!(region.next(20, 10), Some(first));
    }

    #[test]
    fn a_block_keeps_its_stubs_within_a_window_of_its_hot_code() {
        let mut region = Region::new(64 + PARTS * 4 * WINDOW).expect("a memfd region");
        let trampoline = region.next(64, 0).expect("room");
        region.put(trampoline, &[0xc3; 64], &[]);
        region.seal_floor();
        let first = region.next(1000, 200).expect("room");
        region.put(first, &[0x90; 1000], &[0xcc; 200]);
        let open = first.0;
        assert_eq!(first.1, open + WINDOW as u64 - 200);
        // Fill the first window, and go on into the second.
        let mut last = first;
        loop {
            let at = region.next(1000, 200).expect("room in the part");
            region.put(at, &[0x90; 1000], &[0xcc; 200]);
            assert!(at.1 > at.0 && at.1 - at.0 < WINDOW as u64, "stubs within the window");
            if at.0 >= open + WINDOW as u64 {
                assert_eq!(at.0, open + WINDOW as u64, "the next window");
                assert_eq!(at.1, open + 2 * WINDOW as u64 - 200);
                break;
            }
            last = at;
        }
        // Code of the first window can still be patched, hot and cold.
        region.patch(last.0, &[0x90]);
        region.patch(last.1, &[0xcc]);
        // Code longer than a window opens one as long as it needs.
        let long = region.next(WINDOW, 100).expect("room");
        region.put(long, &vec![0x90; WINDOW], &[0xcc; 100]);
        assert_eq!(long.0, open + 2 * WINDOW as u64);
        assert_eq!(long.1, open + 4 * WINDOW as u64 - 100);
        // The rest of that window holds the next code.
        let after = region.next(16, 4).expect("room");
        assert_eq!(after, (open + 3 * WINDOW as u64, long.1 - 4));
    }

    #[test]
    #[should_panic(expected = "a patch outside the code in use")]
    fn the_room_left_of_a_window_is_no_code() {
        let mut region = Region::new(64 + PARTS * 4 * WINDOW).expect("a memfd region");
        let trampoline = region.next(64, 0).expect("room");
        region.put(trampoline, &[0xc3; 64], &[]);
        region.seal_floor();
        let at = region.next(1000, 200).expect("room");
        region.put(at, &[0x90; 1000], &[0xcc; 200]);
        region.patch(at.0 + 2000, &[0x90]);
    }
}

