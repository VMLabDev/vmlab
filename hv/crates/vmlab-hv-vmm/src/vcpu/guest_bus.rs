//! Guest memory as an emulated CPU sees it (DESIGN.md of phase 3d, F2): the
//! `Memory` trait of the emulator over the guest RAM of the VMM, with every
//! address that no RAM holds sent to the MMIO bus that the devices are on.
//!
//! The emulator keeps translated code, and exclusive loads keep a
//! reservation, both against the write generation of the pages they cover.
//! A CPU writes through this adapter, or straight into the mapping through
//! the host page that the adapter handed to its TLB (`Memory::host_page`).
//! A device writes guest RAM through vm-memory, straight into the mapping.
//! A stamped write comes past the bitmap of the region
//! (`WriteDiscard::watch`), which is where the generations move: once per
//! write, for the pages of the write. A device write is always stamped. A
//! write that the kernel makes for another process (vhost) does not come
//! past there, so a machine with an emulated CPU must not give its RAM to a
//! vhost backend.
//!
//! With more than one CPU, a stamped store holds one lock. An exclusive
//! load and an exclusive store of the aarch64 CPU hold none (card #1232):
//! the store checks the generation and then makes one compare and exchange
//! of the host, and a write of the same value between the two is the
//! accepted ABA case (3e DESIGN.md, "Exclusives without the lock").
//!
//! # Stores without stamps (card S3)
//!
//! Only two things read the stamps: translated code and a reservation. A
//! CPU writes a page that holds no translated code straight, without a
//! stamp, a lock or a sequentially consistent operation. The page says so
//! with its watch word (`HostPage`): odd while some CPU holds code that it
//! translated there. The word only grows.
//!
//! - **Code.** A translator makes the word odd (`watch_code`), then takes
//!   the stamp, then reads the code, then checks that the word is still the
//!   same (`watch_holds`). A stamped write makes the word even, then moves
//!   the stamps. A CPU that writes straight reads the word before its write
//!   and again after it, and moves the stamps itself when the word is odd
//!   then (`Memory::wrote_straight`).
//!
//!   Each side stores, then loads what the other stored, which needs a
//!   full fence on both. The writer has none: after the translator makes
//!   the word odd it runs `membarrier(MEMBARRIER_CMD_PRIVATE_EXPEDITED)`,
//!   which puts a full fence into every other running thread of the
//!   process. A straight write whose second load found the word even came
//!   before that fence in its thread, so it is visible when the barrier
//!   returns, and the translator reads its bytes. A write that found the
//!   word odd moves a stamp after the write: if the translator's stamp is
//!   older, the block fails its stamp at the next check, and if it is that
//!   one, the translator also reads the bytes. A write that makes the word
//!   even between the translator's stamp and its check changes the word,
//!   so the block takes no stamp. Without that change a block with a stamp
//!   that holds has an odd word, and every write into its page is stamped.
//!   The translator makes the word odd and runs the barrier under one
//!   mutex, so a translator that finds the word odd knows that the barrier
//!   of whoever made it odd has returned. With one CPU no other thread
//!   writes straight, and there is no barrier.
//! - **Reservations.** An exclusive store needs that no other CPU wrote
//!   the reserved bytes since its load. A straight write moves no stamp, so
//!   the exclusive store is one compare and exchange of the host against
//!   the value that its load read (`compare_and_store`), without a lock. A
//!   store of another CPU after the load that changes the value fails the
//!   exchange. One that writes the same value back is taken as a store
//!   before the load, which is what QEMU's exclusive store, a compare and
//!   exchange, does too. A device write and a stamped write still move the
//!   stamps, so they fail a reservation as before, unless one that leaves
//!   the value as it was lands between the store's check of the stamp and
//!   its exchange: the ABA case that card #1232 accepts.
//!
//! A host without the barrier or without a compare and exchange of 16 bytes
//! runs a machine of more than one CPU as before: every write is stamped.
//!
//! # The GPU watch (phase asahi GZ10b)
//!
//! The GPU model keeps host images of guest textures and learns of a write
//! into their pages from the same words (GU2 of `GS1-GPU.md`, measured in
//! `GZ1-REPORT.md`). A word has two bits: `WATCH_CODE`, which is the odd
//! word above, and `WATCH_GPU`. The count of the writes that ended a watch
//! is above them. A CPU tests both bits after a straight store, in one
//! test as before, and a write that finds either set comes past `wrote`,
//! which clears both and puts each page whose `WATCH_GPU` it cleared into a
//! log (`GpuWatch`). Only a cleared code bit ends code. A device write,
//! the GPU model's own included, clears the bit too: a texture that the GPU
//! rendered into is a changed texture.
//!
//! `GpuWatch::arm_all` sets `WATCH_GPU` of each page with an atomic or, and
//! then runs the barrier, once for all pages (card #3215), with one CPU as
//! well, since the GPU model is not the CPU's thread. A straight write whose second load found the bit clear came
//! before that fence in its thread, so the model's read of the page after
//! the arm sees its bytes. A stamped write loads the word after its bytes
//! in the same way. So a write is either in the image or in the log.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{
    AtomicI8, AtomicI16, AtomicI32, AtomicI64, AtomicU8, AtomicU16, AtomicU32, AtomicU64, Ordering,
    compiler_fence,
};

use parking_lot::ReentrantMutex;
use vm_memory::{Bytes, GuestAddress, GuestMemoryBackend, GuestMemoryRegion};
use vmlab_hv_devices::{GuestMemory, PageWatch};
use vmlab_hv_tcg::{
    CodeStamp, Error, HostPage, Memory, Quiesce, Result, Rmw, WATCH_CODE, WATCH_GPU, WATCHED,
};

use vmlab_hv_tcg_aarch64::track;

use super::VcpuHost;

const PAGE: u64 = 4096;
/// The widest access of the MMIO bus.
const BUS_WIDTH: usize = 8;

/// The most pages that `CodeEnds` keeps. A CPU that did not look for longer
/// than this many looks at every block again.
const ENDED_PAGES: usize = 1 << 14;

/// The writes, of any CPU or device, that made a watch word even
/// (`Memory::code_ends`, card #1284), and their pages (macos-m1 card #3131,
/// I4).
#[derive(Default)]
struct CodeEnds {
    /// One for each page that a write ended.
    count: AtomicU64,
    /// The last of those pages, `ENDED_PAGES` at most: the page of the
    /// count `count` is at the back.
    pages: parking_lot::Mutex<VecDeque<u64>>,
}

impl CodeEnds {
    /// The code of `pages` ended.
    fn add(&self, pages: &[u64]) {
        let mut log = self.pages.lock();
        for page in pages {
            if log.len() == ENDED_PAGES {
                log.pop_front();
            }
            log.push_back(*page);
        }
        self.count.fetch_add(pages.len() as u64, Ordering::SeqCst);
    }

    /// `Memory::code_ended_since`.
    fn since(&self, count: u64, pages: &mut Vec<u64>) -> Option<u64> {
        let log = self.pages.lock();
        let now = self.count.load(Ordering::SeqCst);
        let new = usize::try_from(now.checked_sub(count)?).ok()?;
        pages.extend(log.range(log.len().checked_sub(new)?..));
        Some(now)
    }
}

/// The write generations of one region of RAM.
struct Stamps {
    /// The generation of the whole memory: the count of its stamped writes.
    generation: Arc<AtomicU64>,
    /// The writes that ended translated code, which every region shares.
    ends: Arc<CodeEnds>,
    /// For each page, the generation of its last stamped write.
    pages: Vec<AtomicU64>,
    /// For each page, its watch word: `WATCH_CODE` while a CPU holds code
    /// that it translated there, `WATCH_GPU` while the GPU model keeps an
    /// image of it (`GpuWatch`).
    watch: Vec<AtomicU32>,
    /// The guest address of the region, for the log of `GpuWatch`.
    base: u64,
    /// The pages whose `WATCH_GPU` a write cleared, which every region
    /// shares.
    gpu_log: Arc<parking_lot::Mutex<Vec<u64>>>,
}

impl Stamps {
    /// A write reached the bytes. Their pages hold no code that is known to
    /// hold any more, and no image of the GPU model: the watch bits clear
    /// before the stamps move, and a page whose `WATCH_GPU` this write
    /// cleared goes into the log. `true`: this write ended code
    /// (`Memory::ended_code`).
    fn wrote(&self, offset: usize, len: usize) -> bool {
        if len == 0 {
            self.generation.fetch_add(1, Ordering::SeqCst);
            return false;
        }
        let mut ended = Vec::new();
        let first = offset / PAGE as usize;
        let last = ((offset + len - 1) / PAGE as usize).min(self.pages.len() - 1);
        let pages = first.min(last)..=last;
        for (page, word) in pages.clone().zip(&self.watch[pages.clone()]) {
            let mut now = word.load(Ordering::SeqCst);
            // An exchange fails for another write that cleared the bits, a
            // translator that set `WATCH_CODE` or the GPU model that set
            // `WATCH_GPU` since the load: look again.
            while now & WATCHED != 0 {
                // The bits clear and the count above them moves, so a
                // translator's word is not seen again (`watch_holds`).
                let next = (now | WATCHED).wrapping_add(1);
                match word.compare_exchange(now, next, Ordering::SeqCst, Ordering::SeqCst) {
                    Ok(_) => {
                        if now & WATCH_CODE != 0 {
                            ended.push(self.base + page as u64 * PAGE);
                        }
                        if now & WATCH_GPU != 0 {
                            self.gpu_log.lock().push(self.base + page as u64 * PAGE);
                        }
                        break;
                    }
                    Err(seen) => now = seen,
                }
            }
        }
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        for page in &self.pages[pages] {
            page.store(generation, Ordering::SeqCst);
        }
        // After the stamps: a CPU that sees the count move starts a new
        // epoch and checks the stamp of each block again, which must then
        // be the new one. Before them, a CPU between the two would keep the
        // old stamp for the new epoch, and no later move would come for
        // that write (card #1284).
        if !ended.is_empty() {
            self.ends.add(&ended);
        }
        !ended.is_empty()
    }

    /// Whether a page of the range holds code that a CPU translated or an
    /// image of the GPU model: a write into it must reach `wrote`.
    #[inline(always)]
    fn watched(&self, offset: u64, len: usize) -> bool {
        self.any_bit(offset, len, WATCHED)
    }

    /// Whether a page of the range holds code that a CPU translated.
    #[inline(always)]
    fn holds_code(&self, offset: u64, len: usize) -> bool {
        self.any_bit(offset, len, WATCH_CODE)
    }

    #[inline(always)]
    fn any_bit(&self, offset: u64, len: usize, bits: u32) -> bool {
        let first = (offset / PAGE) as usize;
        let last = ((offset + len.max(1) as u64 - 1) / PAGE) as usize;
        self.watch[first..=last]
            .iter()
            .any(|word| word.load(Ordering::Relaxed) & bits != 0)
    }

    /// The newest generation of the pages of the range.
    fn newest(&self, offset: u64, len: usize) -> u64 {
        let first = (offset / PAGE) as usize;
        let last = ((offset + len.max(1) as u64 - 1) / PAGE) as usize;
        self.pages[first..=last]
            .iter()
            .map(|page| page.load(Ordering::SeqCst))
            .max()
            .unwrap_or(0)
    }
}

struct Region {
    base: u64,
    len: u64,
    stamps: Arc<Stamps>,
    /// The host address of the first byte of the region. The mapping lives
    /// as long as `Shared::memory`, which holds the region.
    host: usize,
    /// The bitmap of the region, inside the same region: a write through
    /// `host` reports itself there, as vm-memory's own writes do.
    bitmap: *const vmlab_hv_devices::WriteDiscard,
}

// SAFETY: `bitmap` points into a region that `Shared::memory` keeps alive,
// and `WriteDiscard` is `Sync`. `host` is a plain address.
unsafe impl Send for Region {}
// SAFETY: as for `Send`: the only pointer is to a `Sync` value that lives
// as long as the region.
unsafe impl Sync for Region {}

/// Copy `bytes.len()` bytes of guest RAM at the host address `from`. An
/// access of 2, 4 or 8 bytes at its own alignment is one host access, so
/// that another CPU never sees half of it (single-copy atomicity).
///
/// # Safety
/// `from` and the bytes after it are inside a live mapping of guest RAM.
#[inline(always)]
unsafe fn copy_in(from: usize, bytes: &mut [u8]) {
    let aligned = from.is_multiple_of(bytes.len().max(1));
    // SAFETY: the caller's promise. Other threads (devices, CPUs) can write
    // the same RAM, so the access is volatile, as vm-memory's are.
    unsafe {
        match (bytes.len(), aligned) {
            (1, _) => bytes[0] = std::ptr::read_volatile(from as *const u8),
            (2, true) => {
                let v = std::ptr::read_volatile(from as *const u16);
                bytes.copy_from_slice(&v.to_le_bytes());
            }
            (4, true) => {
                let v = std::ptr::read_volatile(from as *const u32);
                bytes.copy_from_slice(&v.to_le_bytes());
            }
            (8, true) => {
                let v = std::ptr::read_volatile(from as *const u64);
                bytes.copy_from_slice(&v.to_le_bytes());
            }
            _ => {
                let mut index = 0;
                while index < bytes.len() {
                    let at = from + index;
                    let part = &mut bytes[index..];
                    let size = piece(at, part.len());
                    match size {
                        8 => {
                            let v = std::ptr::read_volatile(at as *const u64);
                            part[..8].copy_from_slice(&v.to_le_bytes());
                        }
                        4 => {
                            let v = std::ptr::read_volatile(at as *const u32);
                            part[..4].copy_from_slice(&v.to_le_bytes());
                        }
                        2 => {
                            let v = std::ptr::read_volatile(at as *const u16);
                            part[..2].copy_from_slice(&v.to_le_bytes());
                        }
                        _ => part[0] = std::ptr::read_volatile(at as *const u8),
                    }
                    index += size;
                }
            }
        }
    }
}

/// The size of the next host access of a copy that has `left` bytes to go
/// at the host address `at`: the largest of 8, 4, 2 and 1 that `at` is
/// aligned to and that is not more than `left` (card #1216). An access of
/// more than 8 bytes, or one that is not aligned to its size, so moves in
/// words, and every part of it that is aligned to 8, 4 or 2 is still one
/// host access, as the elements of a pair need. `left` is at least 1.
#[inline(always)]
fn piece(at: usize, left: usize) -> usize {
    let aligned = 1usize << at.trailing_zeros().min(3);
    let fits = 1usize << (usize::BITS - 1 - left.leading_zeros()).min(3);
    aligned.min(fits)
}

/// Copy `bytes` into guest RAM at the host address `to`, as `copy_in` reads.
///
/// # Safety
/// `to` and the bytes after it are inside a live, writable mapping of guest
/// RAM.
#[inline(always)]
unsafe fn copy_out_to(to: usize, bytes: &[u8]) {
    let aligned = to.is_multiple_of(bytes.len().max(1));
    // SAFETY: the caller's promise, as in `copy_in`.
    unsafe {
        match (bytes.len(), aligned) {
            (1, _) => std::ptr::write_volatile(to as *mut u8, bytes[0]),
            (2, true) => {
                std::ptr::write_volatile(to as *mut u16, u16::from_le_bytes([bytes[0], bytes[1]]))
            }
            (4, true) => std::ptr::write_volatile(
                to as *mut u32,
                u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
            ),
            (8, true) => {
                let mut word = [0u8; 8];
                word.copy_from_slice(bytes);
                std::ptr::write_volatile(to as *mut u64, u64::from_le_bytes(word));
            }
            _ => {
                let mut index = 0;
                while index < bytes.len() {
                    let at = to + index;
                    let part = &bytes[index..];
                    let size = piece(at, part.len());
                    match size {
                        8 => std::ptr::write_volatile(
                            at as *mut u64,
                            u64::from_le_bytes(part[..8].try_into().expect("8 bytes")),
                        ),
                        4 => std::ptr::write_volatile(
                            at as *mut u32,
                            u32::from_le_bytes(part[..4].try_into().expect("4 bytes")),
                        ),
                        2 => std::ptr::write_volatile(
                            at as *mut u16,
                            u16::from_le_bytes(part[..2].try_into().expect("2 bytes")),
                        ),
                        _ => std::ptr::write_volatile(at as *mut u8, part[0]),
                    }
                    index += size;
                }
            }
        }
    }
}

const MEMBARRIER_CMD_PRIVATE_EXPEDITED: libc::c_int = 1 << 3;
const MEMBARRIER_CMD_REGISTER_PRIVATE_EXPEDITED: libc::c_int = 1 << 4;

/// Ask the kernel for the private expedited `membarrier` of this process.
/// `false`: the host has none.
fn register_barrier() -> bool {
    // SAFETY: the command takes no pointer.
    unsafe {
        libc::syscall(
            libc::SYS_membarrier,
            MEMBARRIER_CMD_REGISTER_PRIVATE_EXPEDITED,
            0,
            0,
        ) == 0
    }
}

/// A full memory fence in every running thread of the process.
fn barrier() {
    // SAFETY: the command takes no pointer, and `register_barrier` asked
    // for it.
    let done =
        unsafe { libc::syscall(libc::SYS_membarrier, MEMBARRIER_CMD_PRIVATE_EXPEDITED, 0, 0) };
    // A registered command fails only for a bug of the kernel, and then
    // nothing about the order of the CPUs holds.
    assert_eq!(
        done,
        0,
        "membarrier failed: {}",
        std::io::Error::last_os_error()
    );
}

/// Whether the host has a compare and exchange of 16 bytes.
fn has_cas16() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        std::arch::is_x86_feature_detected!("cmpxchg16b")
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        false
    }
}

/// Compare and exchange the 16 bytes at `at`: `lock cmpxchg16b`, written
/// out because the intrinsic leaves a call of `__atomic_compare_exchange_16`
/// in a build without optimisation, which no library serves.
///
/// # Safety
/// `at` is a live, writable, 16-byte aligned host address, and the host has
/// `cmpxchg16b` (`has_cas16`).
#[cfg(target_arch = "x86_64")]
unsafe fn cas16(at: usize, expected: u128, new: u128) -> bool {
    let swapped: u8;
    // SAFETY: the caller's promise. `rbx` belongs to the compiler, so the
    // low half of the new value goes through another register and `rbx` is
    // put back.
    unsafe {
        std::arch::asm!(
            "xchg {low}, rbx",
            "lock cmpxchg16b xmmword ptr [{at}]",
            "sete {swapped}",
            "mov rbx, {low}",
            at = in(reg) at,
            low = inout(reg) new as u64 => _,
            swapped = out(reg_byte) swapped,
            inout("rax") expected as u64 => _,
            inout("rdx") (expected >> 64) as u64 => _,
            in("rcx") (new >> 64) as u64,
            options(nostack),
        );
    }
    swapped != 0
}

/// Compare and exchange `len` bytes, 1 to 16, at `at`: `expected` and `new`
/// are little-endian in their low bytes. `None`: the host has no such
/// operation.
///
/// # Safety
/// `at` is a live, writable host address aligned to `len`.
unsafe fn compare_exchange(at: usize, len: usize, expected: u128, new: u128) -> Option<bool> {
    let ordering = Ordering::SeqCst;
    // SAFETY: the caller's promise, and every atomic type has the alignment
    // of its size.
    unsafe {
        Some(match len {
            1 => AtomicU8::from_ptr(at as *mut u8)
                .compare_exchange(expected as u8, new as u8, ordering, ordering)
                .is_ok(),
            2 => AtomicU16::from_ptr(at as *mut u16)
                .compare_exchange(
                    (expected as u16).to_le(),
                    (new as u16).to_le(),
                    ordering,
                    ordering,
                )
                .is_ok(),
            4 => AtomicU32::from_ptr(at as *mut u32)
                .compare_exchange(
                    (expected as u32).to_le(),
                    (new as u32).to_le(),
                    ordering,
                    ordering,
                )
                .is_ok(),
            8 => AtomicU64::from_ptr(at as *mut u64)
                .compare_exchange(
                    (expected as u64).to_le(),
                    (new as u64).to_le(),
                    ordering,
                    ordering,
                )
                .is_ok(),
            #[cfg(target_arch = "x86_64")]
            16 if has_cas16() => cas16(at, expected.to_le(), new.to_le()),
            _ => return None,
        })
    }
}

/// One read-modify-write of the host on `len` bytes at `at` (`Rmw`): the
/// value that was there, little-endian in its low bytes. `lock xadd`,
/// `xchg` and `lock cmpxchg` (a loop of it for the others) on x86-64.
/// `None`: the host has no such operation, which is the case for 16 bytes.
///
/// # Safety
/// `at` is a live, writable host address aligned to `len`.
unsafe fn host_atomic(at: usize, len: usize, op: Rmw, operand: u128) -> Option<u128> {
    macro_rules! run {
        ($unsigned:ty, $signed:ty, $atomic:ident, $atomic_signed:ident) => {{
            // SAFETY: the caller's promise, and every atomic type has the
            // alignment of its size. The guest is little-endian, and so is
            // every host that runs it here (`to_le` is no operation).
            let cell = unsafe { $atomic::from_ptr(at as *mut $unsigned) };
            // SAFETY: the same bytes as the same size, signed.
            let signed = unsafe { $atomic_signed::from_ptr(at as *mut $signed) };
            let value = (operand as $unsigned).to_le();
            let order = Ordering::SeqCst;
            let old = match op {
                Rmw::Add => cell.fetch_add(value, order),
                Rmw::Clear => cell.fetch_and(!value, order),
                Rmw::Xor => cell.fetch_xor(value, order),
                Rmw::Set => cell.fetch_or(value, order),
                Rmw::SignedMax => signed.fetch_max(value as $signed, order) as $unsigned,
                Rmw::SignedMin => signed.fetch_min(value as $signed, order) as $unsigned,
                Rmw::UnsignedMax => cell.fetch_max(value, order),
                Rmw::UnsignedMin => cell.fetch_min(value, order),
                Rmw::Swap => cell.swap(value, order),
                Rmw::Compare { expected } => {
                    match cell.compare_exchange(
                        (expected as $unsigned).to_le(),
                        value,
                        order,
                        order,
                    ) {
                        Ok(old) | Err(old) => old,
                    }
                }
            };
            Some(u128::from(<$unsigned>::from_le(old)))
        }};
    }
    match len {
        1 => run!(u8, i8, AtomicU8, AtomicI8),
        2 => run!(u16, i16, AtomicU16, AtomicI16),
        4 => run!(u32, i32, AtomicU32, AtomicI32),
        8 => run!(u64, i64, AtomicU64, AtomicI64),
        _ => None,
    }
}

struct Shared {
    memory: GuestMemory,
    regions: Vec<Region>,
    generation: Arc<AtomicU64>,
    /// `Stamps::ends`, which every region shares.
    ends: Arc<CodeEnds>,
    identity: u64,
    host: Arc<dyn VcpuHost>,
    transaction: Arc<ReentrantMutex<()>>,
    /// More than one CPU writes this memory.
    serialize: bool,
    /// A CPU writes a page without a code watch straight, without a stamp
    /// (the module comment).
    direct: bool,
    /// Held while a translator makes a watch word odd and runs the barrier.
    watching: parking_lot::Mutex<()>,
    /// `Stamps::gpu_log`.
    gpu_log: Arc<parking_lot::Mutex<Vec<u64>>>,
    /// Whether the barrier that `GpuWatch::arm` runs is registered: asked
    /// for at the first arm.
    gpu_barrier: std::sync::OnceLock<bool>,
    /// The ranges, as (base, end), that a CPU reads and does not write: a
    /// flash bank that the machine maps as memory.
    roms: Vec<(u64, u64)>,
}

impl Shared {
    /// The region of RAM that holds the whole range, and the offset in it.
    #[inline(always)]
    fn ram(&self, address: u64, len: usize) -> Option<(&Region, u64)> {
        self.regions.iter().find_map(|region| {
            let offset = address.checked_sub(region.base)?;
            (offset.checked_add(len as u64)? <= region.len).then_some((region, offset))
        })
    }

    fn is_rom(&self, address: u64) -> bool {
        self.roms
            .iter()
            .any(|(base, end)| *base <= address && address < *end)
    }

    /// Whether RAM holds a part of the range. Such an access reaches over
    /// the end of a region: no bus access is made for its other part.
    fn touches_ram(&self, address: u64, len: usize) -> bool {
        let end = address.saturating_add(len as u64);
        self.regions
            .iter()
            .any(|region| address < region.base + region.len && region.base < end)
    }

    /// `Memory::read` of a CPU whose device accesses `device` counts.
    #[inline]
    fn read(&self, device: &mut DeviceTimes, address: u64, bytes: &mut [u8]) -> Result<()> {
        // RAM is read straight from its mapping: vm-memory's read takes a
        // lookup and a slice per access, which was a third of the time of
        // a boot (card C13).
        if let Some((region, offset)) = self.ram(address, bytes.len()) {
            // SAFETY: `ram` found the whole range inside the region, whose
            // mapping `Shared::memory` keeps alive.
            unsafe { copy_in(region.host + offset as usize, bytes) };
            return Ok(());
        }
        self.device_read(device, address, bytes, None)
    }

    /// `Memory::write` of a CPU whose counts are `tally`.
    #[inline]
    fn write(&self, tally: Tally<'_>, address: u64, bytes: &[u8]) -> Result<()> {
        if let Some((region, offset)) = self.ram(address, bytes.len()) {
            if self.is_rom(address) {
                return Ok(());
            }
            let host = region.host + offset as usize;
            if self.direct && !region.stamps.watched(offset, bytes.len()) {
                // No code of a CPU there: no stamp (the module comment).
                // SAFETY: `ram` found the whole range inside the region,
                // whose mapping `Shared::memory` keeps alive, and RAM is
                // writable.
                unsafe { copy_out_to(host, bytes) };
                compiler_fence(Ordering::SeqCst);
                if region.stamps.watched(offset, bytes.len()) {
                    *tally.ended += u64::from(region.stamps.wrote(offset as usize, bytes.len()));
                    *tally.own += 1;
                }
                return Ok(());
            }
            // The bitmap clears the watch bits: a code bit set now ends
            // code. A translator that sets one after this look finds its
            // word changed (`watch_holds`).
            *tally.ended += u64::from(region.stamps.holds_code(offset, bytes.len()));
            let _atomic = self.serialize.then(|| self.transaction.lock());
            // SAFETY: as above.
            unsafe { copy_out_to(host, bytes) };
            // The bitmap of the region moves the generations, after the
            // write, as vm-memory reports its own writes.
            // SAFETY: the bitmap is inside the region, as `host` is.
            let bitmap = unsafe { &*region.bitmap };
            vm_memory::bitmap::Bitmap::mark_dirty(bitmap, offset as usize, bytes.len());
            *tally.own += 1;
            return Ok(());
        }
        self.device_write(tally, address, bytes, None)
    }

    /// The generation that a reservation of the range is taken against.
    fn reservation_generation(&self, address: u64, len: usize) -> u64 {
        match self.ram(address, len) {
            Some((region, offset)) => region.stamps.newest(offset, len),
            None => self.generation.load(Ordering::SeqCst),
        }
    }

    /// The device part of `read`, with the CPU out of its run loop while
    /// the device serves it when `quiesce` is given (3e card T3-D4).
    fn device_read(
        &self,
        device: &mut DeviceTimes,
        address: u64,
        bytes: &mut [u8],
        quiesce: Option<&mut dyn Quiesce>,
    ) -> Result<()> {
        if self.touches_ram(address, bytes.len()) {
            return Err(Error::Memory(address));
        }
        let _stands = track::enter(track::What::Device, address);
        let started = std::time::Instant::now();
        let mut away = quiesce;
        if let Some(quiesce) = away.as_deref_mut() {
            quiesce.leave();
        }
        let mut at = address;
        let mut result = Ok(());
        for part in bytes.chunks_mut(BUS_WIDTH) {
            if !self.host.mmio_read(at, part) {
                result = Err(Error::Memory(at));
                break;
            }
            at += part.len() as u64;
        }
        if let Some(quiesce) = away {
            quiesce.enter();
        }
        device.add(started);
        result
    }

    /// The device part of `write`, as `device_read`.
    fn device_write(
        &self,
        tally: Tally<'_>,
        address: u64,
        bytes: &[u8],
        quiesce: Option<&mut dyn Quiesce>,
    ) -> Result<()> {
        if self.touches_ram(address, bytes.len()) {
            return Err(Error::Memory(address));
        }
        let _stands = track::enter(track::What::Device, address);
        let started = std::time::Instant::now();
        let mut away = quiesce;
        if let Some(quiesce) = away.as_deref_mut() {
            quiesce.leave();
        }
        let mut at = address;
        let mut result = Ok(());
        for part in bytes.chunks(BUS_WIDTH) {
            if !self.host.mmio_write(at, part) {
                result = Err(Error::Memory(at));
                break;
            }
            at += part.len() as u64;
        }
        if let Some(quiesce) = away {
            quiesce.enter();
        }
        tally.device.add(started);
        result?;
        // The CPU counts each of its writes as one generation.
        self.generation.fetch_add(1, Ordering::SeqCst);
        *tally.own += 1;
        Ok(())
    }
}

/// The changed-page tracking of the memory for the GPU model (the module
/// comment, "The GPU watch").
struct GpuWatch {
    shared: Arc<Shared>,
}

impl PageWatch for GpuWatch {
    fn arm(&self, address: u64, len: u64) -> bool {
        self.arm_all(&[(address, len)])
    }

    fn arm_all(&self, ranges: &[(u64, u64)]) -> bool {
        let shared = &*self.shared;
        let mut armed = false;
        for &(address, len) in ranges {
            let Ok(bytes) = usize::try_from(len) else {
                return false;
            };
            if bytes == 0 {
                continue;
            }
            let Some((region, offset)) = shared.ram(address, bytes) else {
                return false;
            };
            if !*shared.gpu_barrier.get_or_init(register_barrier) {
                return false;
            }
            let first = (offset / PAGE) as usize;
            let last = ((offset + len - 1) / PAGE) as usize;
            for word in &region.stamps.watch[first..=last] {
                word.fetch_or(WATCH_GPU, Ordering::SeqCst);
            }
            armed = true;
        }
        if armed {
            barrier();
        }
        true
    }

    fn take(&self) -> Vec<u64> {
        std::mem::take(&mut *self.shared.gpu_log.lock())
    }
}

/// The memory of one emulated CPU. Every CPU of a machine has a clone.
#[derive(Clone)]
pub struct GuestBus {
    shared: Arc<Shared>,
    /// The times that the writes through this clone moved the generation.
    own: u64,
    /// The writes through this clone that ended translated code.
    ended: u64,
    /// The device accesses through this clone and their time (3e card
    /// T3-D4: another CPU waits for a CPU that is inside one).
    pub device: DeviceTimes,
}

/// The counts of one CPU that its writes move: the fields of `GuestBus`
/// beside `shared`, borrowed apart from it, so that a write borrows
/// `shared` and does not clone it.
struct Tally<'a> {
    own: &'a mut u64,
    ended: &'a mut u64,
    device: &'a mut DeviceTimes,
}

/// The device accesses of one CPU: how many, how many took longer than
/// `LONG_DEVICE_NS`, their time, and the longest.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeviceTimes {
    pub accesses: u64,
    pub long: u64,
    pub long_ns: u64,
    pub max_ns: u64,
}

/// A device access longer than this is counted apart.
pub const LONG_DEVICE_NS: u64 = 1_000_000;

impl DeviceTimes {
    fn add(&mut self, started: std::time::Instant) {
        let ns = started.elapsed().as_nanos() as u64;
        self.accesses += 1;
        if ns > LONG_DEVICE_NS {
            self.long += 1;
            self.long_ns += ns;
        }
        self.max_ns = self.max_ns.max(ns);
    }
}

impl GuestBus {
    /// The RAM `memory` and the MMIO bus of `host`, for a machine of `cpus`
    /// emulated CPUs. One memory takes one `GuestBus`, and its clones.
    pub fn new(
        memory: GuestMemory,
        host: Arc<dyn VcpuHost>,
        cpus: usize,
    ) -> std::result::Result<Self, String> {
        Self::with_roms(memory, host, cpus, &[])
    }

    /// As `new`. A store of a CPU into one of `roms`, each a base and a
    /// length inside `memory`, changes nothing.
    pub fn with_roms(
        memory: GuestMemory,
        host: Arc<dyn VcpuHost>,
        cpus: usize,
        roms: &[(u64, u64)],
    ) -> std::result::Result<Self, String> {
        let generation = Arc::new(AtomicU64::new(0));
        let ends = Arc::new(CodeEnds::default());
        let gpu_log = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let mut regions = Vec::new();
        for region in memory.iter() {
            let pages = region.len().div_ceil(PAGE);
            let stamps = Arc::new(Stamps {
                generation: generation.clone(),
                ends: ends.clone(),
                pages: (0..pages).map(|_| AtomicU64::new(0)).collect(),
                watch: (0..pages).map(|_| AtomicU32::new(0)).collect(),
                base: region.start_addr().0,
                gpu_log: gpu_log.clone(),
            });
            let watch = stamps.clone();
            if !region
                .get_mmap()
                .bitmap()
                .watch(Box::new(move |offset, len| {
                    watch.wrote(offset, len);
                }))
            {
                return Err("the guest memory has an emulated CPU already".into());
            }
            regions.push(Region {
                base: region.start_addr().0,
                len: region.len(),
                stamps,
                host: region.as_ptr() as usize,
                bitmap: region.get_mmap().bitmap() as *const _,
            });
        }
        // A region whose bitmap discards what a write leaves takes every
        // write through the bitmap. A host page is inside one region.
        let direct = regions.iter().all(|region| {
            // SAFETY: the bitmap is inside the region, which `memory` holds.
            !unsafe { &*region.bitmap }.discards()
                && region.base.is_multiple_of(PAGE)
                && region.len.is_multiple_of(PAGE)
        }) && (cpus <= 1 || (has_cas16() && register_barrier()));
        Ok(Self {
            shared: Arc::new(Shared {
                memory,
                regions,
                generation,
                ends,
                identity: vmlab_hv_tcg::next_identity(),
                host,
                transaction: Arc::new(ReentrantMutex::new(())),
                serialize: cpus > 1,
                direct,
                watching: parking_lot::Mutex::new(()),
                gpu_log,
                gpu_barrier: std::sync::OnceLock::new(),
                roms: roms.iter().map(|(base, len)| (*base, base + len)).collect(),
            }),
            own: 0,
            ended: 0,
            device: DeviceTimes::default(),
        })
    }

    /// Whether a CPU writes a page without translated code straight,
    /// without a stamp (the module comment).
    pub fn writes_straight(&self) -> bool {
        self.shared.direct
    }

    /// The changed-page tracking of this memory for the GPU model (phase
    /// asahi GZ10b): the module comment, "The GPU watch".
    pub fn page_watch(&self) -> Arc<dyn PageWatch> {
        Arc::new(GpuWatch {
            shared: self.shared.clone(),
        })
    }

    /// The region of RAM that holds the whole range, and the offset in it.
    #[inline(always)]
    fn ram(&self, address: u64, len: usize) -> Option<(&Region, u64)> {
        self.shared.ram(address, len)
    }

    /// `shared`, borrowed apart from the counts that a write moves.
    #[inline(always)]
    fn split(&mut self) -> (&Shared, Tally<'_>) {
        (
            &self.shared,
            Tally {
                own: &mut self.own,
                ended: &mut self.ended,
                device: &mut self.device,
            },
        )
    }

    fn copy_out(&self, address: u64, bytes: &mut [u8]) -> Result<()> {
        self.shared
            .memory
            .read_slice(bytes, GuestAddress(address))
            .map_err(|_| Error::Memory(address))
    }
}

impl Memory for GuestBus {
    #[inline]
    fn read(&mut self, address: u64, bytes: &mut [u8]) -> Result<()> {
        self.shared.read(&mut self.device, address, bytes)
    }

    #[inline]
    fn write(&mut self, address: u64, bytes: &[u8]) -> Result<()> {
        let (shared, tally) = self.split();
        shared.write(tally, address, bytes)
    }

    fn read_device(
        &mut self,
        address: u64,
        bytes: &mut [u8],
        quiesce: &mut dyn Quiesce,
    ) -> Result<()> {
        if let Some((region, offset)) = self.ram(address, bytes.len()) {
            // SAFETY: as in `read`.
            unsafe { copy_in(region.host + offset as usize, bytes) };
            return Ok(());
        }
        self.shared
            .device_read(&mut self.device, address, bytes, Some(quiesce))
    }

    fn write_device(
        &mut self,
        address: u64,
        bytes: &[u8],
        quiesce: &mut dyn Quiesce,
    ) -> Result<()> {
        let (shared, tally) = self.split();
        if shared.ram(address, bytes.len()).is_some() {
            return shared.write(tally, address, bytes);
        }
        shared.device_write(tally, address, bytes, Some(quiesce))
    }

    fn generation(&self) -> u64 {
        self.shared.generation.load(Ordering::SeqCst)
    }

    fn code_stamp(&self, address: u64, len: usize) -> Option<CodeStamp> {
        if len == 0 {
            return None;
        }
        let (region, offset) = self.ram(address, len)?;
        Some(CodeStamp {
            identity: self.shared.identity,
            mapping: region.base,
            first_page: offset / PAGE,
            last_page: (offset + len as u64 - 1) / PAGE,
            generation: region.stamps.newest(offset, len),
        })
    }

    fn code_bytes(&self, address: u64, bytes: &mut [u8]) -> bool {
        self.ram(address, bytes.len()).is_some() && self.copy_out(address, bytes).is_ok()
    }

    fn ram_bounds(&self, address: u64) -> Option<(u64, u64)> {
        let (region, _) = self.ram(address, 1)?;
        Some((region.base, region.base + (region.len - 1)))
    }

    fn reservation_generation(&self, address: u64, len: usize) -> u64 {
        self.shared.reservation_generation(address, len)
    }

    fn load_reserved(&mut self, address: u64, bytes: &mut [u8]) -> Result<u64> {
        // No lock (card #1232). The generation first, and a stamped write
        // moves its stamp after its bytes: a stamped or device write that
        // lands between the two reads, or during the read, moves the
        // generation past the one returned, and the store fails.
        let (shared, tally) = self.split();
        let generation = shared.reservation_generation(address, bytes.len());
        shared.read(tally.device, address, bytes)?;
        Ok(generation)
    }

    fn store_conditional(&mut self, address: u64, bytes: &[u8], generation: u64) -> Result<bool> {
        let (shared, tally) = self.split();
        let _atomic = shared.serialize.then(|| shared.transaction.lock());
        if shared.reservation_generation(address, bytes.len()) != generation {
            return Ok(false);
        }
        shared.write(tally, address, bytes)?;
        Ok(true)
    }

    fn transaction_lock(&self) -> Option<Arc<ReentrantMutex<()>>> {
        self.shared
            .serialize
            .then(|| self.shared.transaction.clone())
    }

    fn host_page(&mut self, page: u64) -> Option<HostPage> {
        if !self.shared.direct {
            return None;
        }
        let (region, offset) = self.ram(page, PAGE as usize)?;
        let watch = if self.shared.is_rom(page) {
            0
        } else {
            &region.stamps.watch[(offset / PAGE) as usize] as *const AtomicU32 as usize
        };
        Some(HostPage {
            base: region.host + offset as usize,
            watch,
        })
    }

    fn host_mapping(&self) -> Option<(u64, u64)> {
        self.shared.direct.then_some((self.shared.identity, 0))
    }

    fn watch_code(&mut self, address: u64) -> Option<u32> {
        self.watch_new_code(address).map(|(word, _)| word)
    }

    fn watch_new_code(&mut self, address: u64) -> Option<(u32, bool)> {
        if !self.shared.direct {
            return None;
        }
        let shared = &*self.shared;
        let (region, offset) = shared.ram(address, 1)?;
        let word = &region.stamps.watch[(offset / PAGE) as usize];
        // Under the mutex: a word that another translator made odd has had
        // its barrier.
        let _watching = shared.watching.lock();
        let now = word.load(Ordering::SeqCst);
        if now & WATCH_CODE != 0 {
            return Some((now, false));
        }
        // Only a translator makes an even word odd, and it holds the mutex.
        // The GPU model sets its own bit at any time, so the bit is or-ed in.
        let odd = word.fetch_or(WATCH_CODE, Ordering::SeqCst) | WATCH_CODE;
        if shared.serialize {
            let _stands = track::enter(track::What::Barrier, 0);
            barrier();
        }
        Some((odd, true))
    }

    fn watch_holds(&self, address: u64, word: u32) -> bool {
        // `WATCH_GPU` is the GPU model's: it comes and goes without a
        // write that ends code.
        self.ram(address, 1).is_some_and(|(region, offset)| {
            region.stamps.watch[(offset / PAGE) as usize].load(Ordering::SeqCst) & !WATCH_GPU
                == word & !WATCH_GPU
        })
    }

    fn wrote_straight(&mut self, address: u64, len: usize) {
        if let Some((region, offset)) = self.ram(address, len) {
            self.ended += u64::from(region.stamps.wrote(offset as usize, len));
            self.own += 1;
        }
    }

    fn ended_code(&self) -> u64 {
        self.ended
    }

    fn own_generation(&self) -> Option<u64> {
        self.shared.direct.then_some(self.own)
    }

    /// Only with the watch words in use: a block whose stamp holds has an
    /// odd word, so the first write that changes its bytes makes the word
    /// even and is counted here, also when a device makes it.
    fn code_ends(&self) -> Option<u64> {
        self.shared
            .direct
            .then(|| self.shared.ends.count.load(Ordering::SeqCst))
    }

    fn code_ended_since(&self, count: u64, pages: &mut Vec<u64>) -> Option<u64> {
        if !self.shared.direct {
            return None;
        }
        self.shared.ends.since(count, pages)
    }

    fn holds_code(&self, address: u64) -> Option<bool> {
        self.shared.direct.then(|| {
            self.ram(address, 1)
                .is_some_and(|(region, offset)| region.stamps.holds_code(offset, 1))
        })
    }

    fn compare_and_store(&mut self, address: u64, expected: &[u8], new: &[u8]) -> Result<bool> {
        let (shared, tally) = self.split();
        let len = new.len();
        if shared.direct
            && expected.len() == len
            && !shared.is_rom(address)
            && let Some((region, offset)) = shared.ram(address, len)
            && (region.host + offset as usize).is_multiple_of(len)
        {
            let word = |bytes: &[u8]| {
                let mut wide = [0u8; 16];
                wide[..len].copy_from_slice(bytes);
                u128::from_le_bytes(wide)
            };
            // SAFETY: the range is inside the region, whose mapping
            // `Shared::memory` keeps alive, RAM is writable, and the host
            // address is aligned to the size.
            let swapped = unsafe {
                compare_exchange(
                    region.host + offset as usize,
                    len,
                    word(expected),
                    word(new),
                )
            };
            if let Some(swapped) = swapped {
                if swapped && region.stamps.watched(offset, len) {
                    *tally.ended += u64::from(region.stamps.wrote(offset as usize, len));
                    *tally.own += 1;
                }
                return Ok(swapped);
            }
        }
        // A memory where every write takes the lock, a ROM, the bus, or one
        // CPU on a host without the operation: read, compare and write under
        // the lock, which the caller no longer holds (card #1232).
        let _atomic = shared.serialize.then(|| shared.transaction.lock());
        let mut now = [0u8; 16];
        let now = &mut now[..expected.len()];
        shared.read(tally.device, address, now)?;
        if now != expected {
            return Ok(false);
        }
        shared.write(tally, address, new)?;
        Ok(true)
    }

    /// The host's own read-modify-write where `compare_and_store` makes its
    /// compare and exchange (`host_atomic`), else the loop of the default.
    fn atomic(&mut self, address: u64, bytes: usize, op: Rmw, operand: u128) -> Result<u128> {
        let (shared, tally) = self.split();
        if shared.direct
            && !shared.is_rom(address)
            && let Some((region, offset)) = shared.ram(address, bytes)
            && (region.host + offset as usize).is_multiple_of(bytes)
        {
            // SAFETY: as for `compare_and_store`.
            let old = unsafe { host_atomic(region.host + offset as usize, bytes, op, operand) };
            if let Some(old) = old {
                let wrote = op.apply(old, operand, bytes).is_some();
                if wrote && region.stamps.watched(offset, bytes) {
                    *tally.ended += u64::from(region.stamps.wrote(offset as usize, bytes));
                    *tally.own += 1;
                }
                return Ok(old);
            }
        }
        let mut old = [0u8; 16];
        loop {
            self.read(address, &mut old[..bytes])?;
            let value = u128::from_le_bytes(old);
            let new = op.apply(value, operand, bytes).unwrap_or(value);
            if self.compare_and_store(
                address,
                &value.to_le_bytes()[..bytes],
                &new.to_le_bytes()[..bytes],
            )? {
                return Ok(value);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{copy_in, copy_out_to, piece};

    #[test]
    fn a_piece_is_aligned_and_fits() {
        for at in 0..64usize {
            for left in 1..40usize {
                let size = piece(at, left);
                assert!([1, 2, 4, 8].contains(&size), "{at} {left}");
                assert!(at.is_multiple_of(size) && size <= left, "{at} {left}");
                // Nothing larger would do.
                let larger = size * 2;
                assert!(
                    larger > 8 || !at.is_multiple_of(larger) || larger > left,
                    "{at} {left}"
                );
            }
        }
    }

    #[test]
    fn the_copies_move_every_byte_at_every_offset_and_length() {
        let source: Vec<u8> = (0..96u8).map(|n| n.wrapping_mul(37) ^ 0x5a).collect();
        // A buffer of words, so that its offsets are the host alignments.
        let mut ram = vec![0u64; 12];
        for offset in 0..24usize {
            for len in 0..48usize {
                ram.fill(0);
                let base = ram.as_mut_ptr() as usize;
                // SAFETY: offset + len is inside the 96 bytes of `ram`.
                unsafe { copy_out_to(base + offset, &source[..len]) };
                let mut bytes = [0u8; 96];
                for (n, word) in ram.iter().enumerate() {
                    bytes[n * 8..n * 8 + 8].copy_from_slice(&word.to_le_bytes());
                }
                assert_eq!(
                    &bytes[offset..offset + len],
                    &source[..len],
                    "{offset} {len}"
                );
                assert!(bytes[..offset].iter().all(|&b| b == 0), "{offset} {len}");
                assert!(
                    bytes[offset + len..].iter().all(|&b| b == 0),
                    "{offset} {len}"
                );
                let mut back = vec![0u8; len];
                // SAFETY: as above.
                unsafe { copy_in(base + offset, &mut back) };
                assert_eq!(back, &source[..len], "{offset} {len}");
            }
        }
    }
}
