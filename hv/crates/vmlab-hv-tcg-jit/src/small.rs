//! The heap of the threads that run vCPUs, on huge pages (macos-m1 card
//! #3695, G2370).
//!
//! The host moves small pages to make room for huge ones of any program. A
//! thread that touches a page meanwhile sleeps until the move is over, and a
//! vCPU that sleeps holds up the guest and every other vCPU: 330 ms in a
//! measured boot, for the record of a block. A huge page is not moved for
//! that. The heap of the C library grows by small steps, so it gets small
//! pages, also on a host that gives huge ones to every program.
//!
//! A program that has [`Heap`] as its global allocator and calls [`start`]
//! gives the threads that called [`use_here`] memory of a pool. The pool is
//! one range of addresses. A thread touches it from the front, a little ahead
//! of what is in use, so that no vCPU waits while the host looks for a huge
//! page. When it is behind, an allocation goes to the heap of the system.
//! Memory that is given back serves later allocations of its class, and the
//! host never gets it back.
//!
//! Sources read: the Linux man pages of `mmap(2)` and `madvise(2)`.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::thread::Thread;

use crate::region::{HUGE_PAGE, PATIENCE, keep, make_pages, touch};

/// The addresses of the pool.
const SPAN: usize = 16 << 30;
/// What the thread keeps ready.
const AHEAD: usize = 32 << 20;
/// What a class of small items takes from the pool at a time.
const SLAB: usize = 64 << 10;
/// The alignment of every item.
const ALIGN: usize = 64;
/// The largest item. A larger one is a mapping of its own.
const MOST: usize = 1 << 20;
const CLASSES: usize = 56;

/// The class of an allocation of `size` bytes, and the bytes that it takes:
/// steps of 64 bytes up to 1 KiB, and four steps for each doubling after.
fn class(size: usize) -> (usize, usize) {
    if size <= 1024 {
        let steps = size.div_ceil(ALIGN).max(1);
        return (steps - 1, steps * ALIGN);
    }
    let doubling = (size - 1).ilog2() as usize;
    let (below, step) = (1 << doubling, 1 << (doubling - 2));
    let steps = (size - below).div_ceil(step);
    (16 + (doubling - 10) * 4 + steps - 1, below + steps * step)
}

/// The free memory of one class.
#[derive(Default)]
struct Class {
    /// The first free item, or 0. Each one holds the address of the next.
    free: usize,
    /// The part of the last slab that was never given.
    next: usize,
    end: usize,
}

struct Pool {
    start: usize,
    len: usize,
    /// The bytes from the front that are touched, and that the classes took.
    made: AtomicUsize,
    taken: AtomicUsize,
    classes: [Mutex<Class>; CLASSES],
    /// The thread that touches.
    thread: OnceLock<Thread>,
}

/// One for the process, whose end is the end of its memory.
static POOL: OnceLock<Option<Pool>> = OnceLock::new();

thread_local! {
    /// Whether the thread allocates from the pool. No destructor, so that the
    /// allocator can read it at any time.
    static HERE: Cell<bool> = const { Cell::new(false) };
}

/// The global allocator of a program that runs vCPUs. Without [`start`] it is
/// that of the system.
pub struct Heap;

/// The most that [`reserve`] gives.
const MOST_RESERVE: usize = 2 << 30;
static RESERVE: AtomicBool = AtomicBool::new(false);

/// This process runs one guest that needs much memory for its code and the
/// records of it: [`start`] and the region of the code make huge pages before
/// the guest runs, as many as [`reserve`] says. A host whose memory is in
/// small pieces has few huge pages left while a guest runs, and it moves other
/// memory to make one (card #3695).
pub fn make_reserves() {
    RESERVE.store(true, Ordering::Relaxed);
}

/// The bytes that the pool and the region of the code each make huge pages for
/// before the guest runs: a sixteenth of what the host has available, and 2
/// GiB at most. 0 without [`make_reserves`] or without a pool, and in a control
/// group with a memory limit: there the reserve can take the memory that the
/// RAM of the guest needs, or that of another machine in the group.
pub fn reserve() -> usize {
    if !RESERVE.load(Ordering::Relaxed) || !started() {
        return 0;
    }
    let group = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
    if is_limited(std::path::Path::new("/sys/fs/cgroup"), &group) {
        return 0;
    }
    let text = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    reserve_of(&text)
}

/// Whether the control group that `group`, the text of `/proc/self/cgroup`,
/// names below `root`, or one above it, has a memory limit (version 2).
fn is_limited(root: &std::path::Path, group: &str) -> bool {
    let Some(path) = group.lines().find_map(|line| line.strip_prefix("0::/")) else {
        return false;
    };
    let own = root.join(path);
    own.ancestors()
        .take_while(|dir| dir.starts_with(root))
        .flat_map(|dir| ["memory.max", "memory.high"].map(|file| dir.join(file)))
        .filter_map(|file| std::fs::read_to_string(file).ok())
        .any(|limit| limit.trim() != "max")
}

fn reserve_of(meminfo: &str) -> usize {
    let line = meminfo
        .lines()
        .find_map(|l| l.strip_prefix("MemAvailable:"));
    let kib = line.and_then(|l| l.split_ascii_whitespace().next()?.parse::<usize>().ok());
    (kib.unwrap_or(0) / 16 * 1024).min(MOST_RESERVE)
}

/// Have a pool from now on. A host that refuses it keeps the heap of the
/// system.
pub fn start() {
    let mut new = false;
    let pool = POOL.get_or_init(|| {
        new = true;
        Pool::map(SPAN)
    });
    if new && let Some(pool) = pool {
        pool.make_ahead(AHEAD.max(reserve()));
        let thread = std::thread::Builder::new()
            .name("record-pages".into())
            .spawn(move || {
                loop {
                    pool.touch_ahead();
                    std::thread::park();
                }
            });
        // Without the thread what is touched now is all of it.
        if let Ok(thread) = thread {
            let _ = pool.thread.set(thread.thread().clone());
        }
    }
}

/// The calling thread allocates from the pool until the guard goes.
pub fn use_here() -> Here {
    Here(HERE.replace(true))
}

/// The guard of [`use_here`], with what was before.
pub struct Here(bool);

impl Drop for Here {
    fn drop(&mut self) {
        HERE.set(self.0);
    }
}

/// The calling thread allocates from the pool until it ends.
#[inline]
pub fn stay_here() {
    HERE.set(true);
}

/// Whether there is a pool.
pub fn started() -> bool {
    pool().is_some()
}

fn pool() -> Option<&'static Pool> {
    POOL.get()?.as_ref()
}

impl Heap {
    /// The pool, when it holds `at`.
    #[inline]
    fn owner(at: *mut u8) -> Option<&'static Pool> {
        pool().filter(|pool| pool.holds(at))
    }
}

// SAFETY: an item of the pool is of one owner at a time, with the size and the
// alignment of its layout (`Pool::alloc`), and goes back to the pool that
// holds its address. Everything else is of the system's allocator, and goes
// back to it.
unsafe impl GlobalAlloc for Heap {
    #[inline]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if HERE.get()
            && let Some(at) = pool().and_then(|pool| pool.alloc(layout))
        {
            return at.as_ptr();
        }
        // SAFETY: the caller's promise.
        unsafe { System.alloc(layout) }
    }

    #[inline]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if HERE.get()
            && let Some(at) = pool().and_then(|pool| pool.alloc(layout))
        {
            // SAFETY: the item has the bytes of its layout.
            unsafe { at.write_bytes(0, layout.size()) };
            return at.as_ptr();
        }
        // SAFETY: the caller's promise.
        unsafe { System.alloc_zeroed(layout) }
    }

    #[inline]
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        match Self::owner(at) {
            // SAFETY: the caller's promise, and the pool holds the item.
            Some(pool) => unsafe { pool.dealloc(at, layout) },
            // SAFETY: what is not of the pool is of the system.
            None => unsafe { System.dealloc(at, layout) },
        }
    }

    #[inline]
    unsafe fn realloc(&self, at: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let owner = Self::owner(at);
        if owner.is_none() && !HERE.get() {
            // SAFETY: the caller's promise, and the item is of the system.
            return unsafe { System.realloc(at, layout, size) };
        }
        if owner.is_some() && size <= MOST && class(size) == class(layout.size()) {
            return at;
        }
        // SAFETY: the caller's promise: `size` is not 0 and fits a layout,
        // the old item is of this allocator, and the new one is another.
        unsafe {
            let new = self.alloc(Layout::from_size_align_unchecked(size, layout.align()));
            if !new.is_null() {
                std::ptr::copy_nonoverlapping(at, new, size.min(layout.size()));
                self.dealloc(at, layout);
            }
            new
        }
    }
}

/// Put the memory at `at` on huge pages now, where they fit into its `len`
/// bytes. For a table that vCPUs read at places all over it.
///
/// # Safety
/// The caller has the bytes, and no other thread uses them yet.
pub unsafe fn make_huge(at: *mut u8, len: usize) {
    let skip = (at as usize).next_multiple_of(HUGE_PAGE) - at as usize;
    let len = len.saturating_sub(skip) / HUGE_PAGE * HUGE_PAGE;
    if len > 0 {
        // SAFETY: inside the caller's bytes. The advice changes no content.
        unsafe {
            let at = at.add(skip);
            libc::madvise(at.cast(), len, libc::MADV_HUGEPAGE);
            keep(at, len);
            make_pages(at, len, PATIENCE);
        }
    }
}

/// A table of one vCPU that it reads at places all over it, on huge pages
/// where the host gives them: at most one entry of the host's TLB for 2 MiB.
pub struct Table<T> {
    at: NonNull<T>,
    len: usize,
}

// SAFETY: the table owns its items, as a `Box<[T]>` does.
unsafe impl<T: Send> Send for Table<T> {}

impl<T> Table<T> {
    fn layout(len: usize) -> Layout {
        let items = Layout::array::<T>(len).expect("the size of a table");
        items.align_to(HUGE_PAGE).expect("the alignment of a table")
    }

    /// A table of `len` items, each made by `item`.
    pub fn new(len: usize, item: impl Fn() -> T) -> Self {
        let layout = Self::layout(len);
        assert!(layout.size() > 0);
        // SAFETY: the layout is not empty.
        let bytes = unsafe { std::alloc::alloc(layout) };
        let Some(at) = NonNull::new(bytes.cast::<T>()) else {
            std::alloc::handle_alloc_error(layout);
        };
        if started() {
            // SAFETY: the bytes are of this function alone.
            unsafe { make_huge(bytes, layout.size()) };
        }
        for n in 0..len {
            // SAFETY: inside of the bytes, which `layout` aligned for a `T`.
            unsafe { at.add(n).write(item()) };
        }
        Self { at, len }
    }
}

impl<T> std::ops::Deref for Table<T> {
    type Target = [T];

    #[inline(always)]
    fn deref(&self) -> &[T] {
        // SAFETY: `new` wrote so many items, and they live as long as this.
        unsafe { std::slice::from_raw_parts(self.at.as_ptr(), self.len) }
    }
}

impl<T> Drop for Table<T> {
    fn drop(&mut self) {
        // SAFETY: the items of `new`, and its memory with the same layout.
        unsafe {
            std::ptr::slice_from_raw_parts_mut(self.at.as_ptr(), self.len).drop_in_place();
            std::alloc::dealloc(self.at.as_ptr().cast(), Self::layout(self.len));
        }
    }
}

impl Pool {
    /// `len` bytes of addresses, which have no memory yet.
    fn map(len: usize) -> Option<Self> {
        // SAFETY: a new mapping at an address that the kernel picks. The
        // advice changes no content, and a host that refuses it keeps small
        // pages.
        let at = unsafe {
            let at = libc::mmap(
                std::ptr::null_mut(),
                len + HUGE_PAGE,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE,
                -1,
                0,
            );
            if at == libc::MAP_FAILED {
                return None;
            }
            libc::madvise(at, len + HUGE_PAGE, libc::MADV_HUGEPAGE);
            libc::madvise(at, len + HUGE_PAGE, libc::MADV_DONTDUMP);
            keep(at.cast(), len + HUGE_PAGE);
            at
        };
        Some(Self {
            start: (at as usize).next_multiple_of(HUGE_PAGE),
            len,
            made: AtomicUsize::new(0),
            taken: AtomicUsize::new(0),
            classes: std::array::from_fn(|_| Mutex::default()),
            thread: OnceLock::new(),
        })
    }

    #[inline]
    fn holds(&self, at: *mut u8) -> bool {
        (self.start..self.start + self.len).contains(&(at as usize))
    }

    /// Make huge pages of the first `len` bytes, before a guest runs.
    fn make_ahead(&self, len: usize) {
        let len = len.next_multiple_of(HUGE_PAGE).min(self.len);
        // SAFETY: as in `touch_ahead`.
        unsafe { make_pages(self.start as *mut u8, len, PATIENCE) };
        self.made.store(len, Ordering::Release);
    }

    /// Touch the pages up to `AHEAD` after what is taken. Only one thread
    /// calls this at a time.
    fn touch_ahead(&self) {
        loop {
            let made = self.made.load(Ordering::Relaxed);
            let wanted = (self.taken.load(Ordering::Relaxed) + AHEAD).min(self.len);
            if made >= wanted {
                return;
            }
            // SAFETY: inside the mapping, which stays, and no one has the
            // bytes from `made` on.
            unsafe { touch((self.start as *mut u8).add(made), HUGE_PAGE) };
            self.made.store(made + HUGE_PAGE, Ordering::Release);
        }
    }

    /// `bytes` of touched memory, or `None` when the thread is behind.
    fn take(&self, bytes: usize) -> Option<usize> {
        let made = self.made.load(Ordering::Acquire);
        let taken = self
            .taken
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |taken| {
                (taken + bytes <= made).then_some(taken + bytes)
            });
        let left = made - taken.map_or(made, |taken| taken + bytes);
        if left <= AHEAD - HUGE_PAGE
            && made < self.len
            && let Some(thread) = self.thread.get()
        {
            thread.unpark();
        }
        Some(self.start + taken.ok()?)
    }

    fn class(&self, n: usize) -> MutexGuard<'_, Class> {
        self.classes[n].lock().unwrap_or_else(|e| e.into_inner())
    }

    fn alloc(&self, layout: Layout) -> Option<NonNull<u8>> {
        if layout.size() > MOST || layout.align() > ALIGN {
            return None;
        }
        let (n, size) = class(layout.size());
        let mut class = self.class(n);
        let at = if class.free != 0 {
            let at = class.free;
            // SAFETY: a free item holds the address of the next one
            // (`dealloc`), and is of this class alone.
            class.free = unsafe { (at as *const usize).read() };
            at
        } else {
            if class.end - class.next < size {
                // A large item takes no more than itself.
                let bytes = if size > SLAB / 4 { size } else { SLAB };
                class.next = self.take(bytes)?;
                class.end = class.next + bytes;
            }
            let at = class.next;
            class.next += size;
            at
        };
        NonNull::new(at as *mut u8)
    }

    /// # Safety
    /// `at` is from [`Pool::alloc`] of this pool with a layout of the same
    /// class, and nothing uses it.
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        let mut class = self.class(class(layout.size()).0);
        // SAFETY: the item is of this class, free from now on, and large and
        // aligned enough for the address.
        unsafe { at.cast::<usize>().write(class.free) };
        class.free = at as usize;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_size_has_a_class_that_holds_it() {
        let mut last = (0, 0x40);
        for size in 1..=MOST {
            let (n, bytes) = class(size);
            assert!(n < CLASSES && bytes >= size && bytes.is_multiple_of(ALIGN));
            // One class has one size.
            assert!(n == last.0 && bytes == last.1 || n == last.0 + 1 && bytes > last.1);
            last = (n, bytes);
        }
        assert_eq!(last, (CLASSES - 1, MOST));
    }

    /// A table starts at a huge page, and its items end with it, each one time.
    #[test]
    fn a_table_starts_at_a_huge_page_and_ends_its_items() {
        let item = std::sync::Arc::new(());
        let table = Table::new(1000, || (Cell::new(7u64), item.clone()));
        assert!((table.as_ptr() as usize).is_multiple_of(HUGE_PAGE));
        assert!(table.len() == 1000 && table.iter().all(|(of, _)| of.get() == 7));
        table[999].0.set(8);
        assert_eq!((table[998].0.get(), table[999].0.get()), (7, 8));
        assert_eq!(std::sync::Arc::strong_count(&item), 1001);
        drop(table);
        assert_eq!(std::sync::Arc::strong_count(&item), 1);
    }

    /// The pages are touched before an allocation has them, and the pool
    /// gives nothing that is not.
    #[test]
    fn the_pool_gives_only_memory_that_is_touched_and_takes_it_back() {
        let pool = Pool::map(4 * HUGE_PAGE).expect("8 MiB of addresses");
        let layout = Layout::from_size_align(200, 8).unwrap();
        assert_eq!(pool.alloc(layout), None, "nothing is touched");
        pool.touch_ahead();
        assert_eq!(pool.made.load(Ordering::Relaxed), pool.len);
        let mut there = vec![0u8; pool.len / 4096];
        // SAFETY: the range is mapped, and the list has a byte for each page.
        let asked =
            unsafe { libc::mincore(pool.start as *mut _, pool.len, there.as_mut_ptr().cast()) };
        assert_eq!(asked, 0);
        assert!(
            there.iter().all(|page| page & 1 == 1),
            "a page is not there"
        );
        let mut given = Vec::new();
        while let Some(at) = pool.alloc(layout) {
            assert!(pool.holds(at.as_ptr()) && (at.as_ptr() as usize).is_multiple_of(ALIGN));
            // SAFETY: the item has 200 bytes, which no other one has.
            unsafe { at.write_bytes(given.len() as u8, 200) };
            given.push(at);
        }
        assert_eq!(given.len(), pool.len / SLAB * (SLAB / 256));
        for (n, at) in given.iter().enumerate() {
            // SAFETY: written above.
            let bytes = unsafe { std::slice::from_raw_parts(at.as_ptr(), 200) };
            assert!(bytes.iter().all(|byte| *byte == n as u8), "item {n}");
        }
        let (one, other) = (given[7], given[9]);
        // SAFETY: both are of the pool, with this layout, and not used again.
        unsafe {
            pool.dealloc(one.as_ptr(), layout);
            pool.dealloc(other.as_ptr(), layout);
        }
        assert_eq!(
            [pool.alloc(layout), pool.alloc(layout)],
            [Some(other), Some(one)]
        );
        assert_eq!(pool.alloc(layout), None);
        // Too large, or aligned too far, for the pool.
        for (size, align) in [(MOST + 1, 8), (64, 128)] {
            let layout = Layout::from_size_align(size, align).unwrap();
            assert_eq!(pool.alloc(layout), None);
        }
    }

    /// The allocator as the threads of vCPUs use it: items of all sizes, given
    /// back also by a thread that does not allocate from the pool.
    #[test]
    fn eight_threads_use_the_pool_of_the_process() {
        start();
        let heap = &Heap;
        let (give, back) = std::sync::mpsc::channel::<(usize, Layout, u8)>();
        std::thread::scope(|scope| {
            for thread in 0..8u8 {
                let give = give.clone();
                scope.spawn(move || {
                    let _here = use_here();
                    for n in 0..20_000usize {
                        let size = if n % 97 == 0 {
                            300_000
                        } else {
                            8 + n * 37 % 9000
                        };
                        let layout = Layout::from_size_align(size, 8).unwrap();
                        // SAFETY: no layout is empty. The item has the bytes
                        // of its layout, and grows by `realloc` before anyone
                        // else has it.
                        unsafe {
                            let at = heap.alloc_zeroed(layout);
                            assert!((0..size).all(|n| *at.add(n) == 0));
                            at.write_bytes(thread, size);
                            let at = heap.realloc(at, layout, size + 500);
                            at.add(size).write_bytes(thread, 500);
                            let layout = Layout::from_size_align(size + 500, 8).unwrap();
                            give.send((at as usize, layout, thread)).unwrap();
                        }
                    }
                });
            }
            drop(give);
            for (at, layout, thread) in back {
                // SAFETY: the thread wrote every byte and gave the item away.
                unsafe {
                    let bytes = std::slice::from_raw_parts(at as *const u8, layout.size());
                    assert!(bytes.iter().all(|byte| *byte == thread));
                    heap.dealloc(at as *mut u8, layout);
                }
            }
        });
        let pool = pool().expect("a pool");
        assert!(
            pool.taken.load(Ordering::Relaxed) > 0,
            "every item is of the system"
        );
        // This thread did not ask for the pool.
        let layout = Layout::from_size_align(200, 8).unwrap();
        // SAFETY: the layout is not empty, and the item goes back at once.
        unsafe {
            let at = heap.alloc(layout);
            assert!(!pool.holds(at));
            heap.dealloc(at, layout);
        }
    }

    /// A host with little memory gives little of it away before the guest runs.
    #[test]
    fn the_reserve_is_a_part_of_what_the_host_has() {
        assert_eq!(
            reserve_of("MemFree: 1 kB\nMemAvailable: 16777216 kB\n"),
            1 << 30
        );
        assert_eq!(reserve_of("MemAvailable: 134217728 kB\n"), 2 << 30);
        assert_eq!(reserve_of("MemFree: 16777216 kB\n"), 0);
        // This process never asked for one.
        assert_eq!(reserve(), 0);
    }

    /// The merge check has a limit of 24 GB. Two machines with a reserve each
    /// reached it, and their tests took 14 times as long.
    #[test]
    fn a_group_with_a_memory_limit_is_seen_also_from_below() {
        let root = std::env::temp_dir().join(format!("vmlab-group-{}", std::process::id()));
        let own = root.join("user/job/part");
        std::fs::create_dir_all(&own).unwrap();
        let put = |dir: &str, text: &str| {
            std::fs::write(root.join(dir).join("memory.max"), text).unwrap();
        };
        put("user/job/part", "max\n");
        put("user/job", "max\n");
        let group = "1:name=other:/x\n0::/user/job/part\n";
        let before = is_limited(&root, group);
        put("user/job", "25769803776\n");
        let after = is_limited(&root, group);
        let beside = is_limited(&root, "0::/user\n");
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!((before, after, beside), (false, true, false));
    }

    /// The KiB of the mapping at `at` that are on huge pages.
    fn huge_kib(at: usize) -> usize {
        let maps = std::fs::read_to_string("/proc/self/smaps").expect("the maps of the process");
        let mut inside = false;
        let huge = maps.lines().find_map(|line| {
            let mut words = line.split_ascii_whitespace();
            let first = words.next()?;
            if let Some((from, to)) = first.split_once('-') {
                let hex = |text| usize::from_str_radix(text, 16).unwrap();
                inside = (hex(from)..hex(to)).contains(&at);
            }
            (inside && first == "AnonHugePages:").then(|| words.next()?.parse().ok())?
        });
        huge.expect("a mapping")
    }

    /// Whether the host gives a program a huge page at all.
    fn host_has_huge_pages() -> bool {
        let mode = std::fs::read_to_string("/sys/kernel/mm/transparent_hugepage/enabled");
        let has = mode.is_ok_and(|mode| !mode.contains("[never]"));
        if !has {
            eprintln!("SKIP: a host without huge pages");
        }
        has
    }

    /// What this file is for. A host with little free memory gives fewer huge
    /// pages than all.
    #[test]
    fn the_pool_is_on_huge_pages() {
        if !host_has_huge_pages() {
            return;
        }
        let pool = Pool::map(16 << 20).expect("16 MiB of addresses");
        pool.make_ahead(pool.len);
        let huge = huge_kib(pool.start);
        eprintln!("{huge} KiB on huge pages");
        assert!(huge >= HUGE_PAGE >> 10, "{huge} KiB on huge pages");
    }

    /// Card #3695: a page fault on a host with no free huge page gives small
    /// pages. Here the bytes have small pages, as after such a fault.
    #[test]
    fn small_pages_of_a_full_host_become_huge_ones() {
        if !host_has_huge_pages() {
            return;
        }
        let pool = Pool::map(4 * HUGE_PAGE).expect("8 MiB of addresses");
        let at = pool.start as *mut u8;
        // SAFETY: the bytes are of this test alone.
        unsafe {
            libc::madvise(at.cast(), pool.len, libc::MADV_NOHUGEPAGE);
            at.write_bytes(7, pool.len);
            libc::madvise(at.cast(), pool.len, libc::MADV_HUGEPAGE);
            assert_eq!(huge_kib(pool.start), 0);
            // A full host needs a while.
            make_pages(at, pool.len, std::time::Duration::from_secs(20));
            assert!(
                std::slice::from_raw_parts(at, pool.len)
                    .iter()
                    .all(|byte| *byte == 7)
            );
        }
        assert!(huge_kib(pool.start) >= HUGE_PAGE >> 10);
    }

    /// Card #3695: the host swapped the records out, and their huge pages came
    /// back as small ones.
    #[test]
    fn the_host_does_not_swap_the_pool_or_the_table_out() {
        if !crate::region::tests::may_lock() {
            return;
        }
        let locked = |at: usize| {
            let maps = std::fs::read_to_string("/proc/self/smaps").expect("the maps");
            let mut inside = false;
            let flags = maps.lines().find(|line| {
                let first = line.split_ascii_whitespace().next().unwrap_or_default();
                if let Some((from, to)) = first.split_once('-') {
                    let hex = |text| usize::from_str_radix(text, 16).unwrap();
                    inside = (hex(from)..hex(to)).contains(&at);
                }
                inside && first == "VmFlags:"
            });
            flags.expect("a mapping").contains(" lo")
        };
        let pool = Pool::map(4 * HUGE_PAGE).expect("8 MiB of addresses");
        assert!(locked(pool.start));
        let mut table = vec![0u8; 4 * HUGE_PAGE];
        let middle = table.as_ptr() as usize + 2 * HUGE_PAGE;
        assert!(!locked(middle));
        // SAFETY: the bytes are of this test alone.
        unsafe { make_huge(table.as_mut_ptr(), table.len()) };
        assert!(locked(middle));
    }
}
