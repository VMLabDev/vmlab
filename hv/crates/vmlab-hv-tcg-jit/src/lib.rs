//! The x86-64 JIT of vmlab-hv's emulators (phase 3e, DESIGN.md H15).
//!
//! It compiles a block of the pre-decoded form of `vmlab_hv_tcg_ir::block`
//! to host code and knows no guest architecture. The pieces:
//!
//! - `asm`: the assembler.
//! - `links`: the jumps that lead from block to block (H5).
//! - `region`: the code memory, one `memfd` mapped twice (H13d, Q3).
//! - `emit`: the one-pass allocator with its spill (H3), the inline forms of
//!   the operations of one word and of the common ones of two words, the
//!   guards and their stubs (H9), the inlined loads and stores of 1 to 16
//!   bytes over the fast TLB (H7), the flags of H8 (a comparison as host
//!   flags, and the inline forms of a lazy condition), the direct calls of
//!   helpers (H12), and the thunk through which every other effect runs.
//! - `tlb`: the layout of the fast TLB and its fill and flush (H7).
//! - `perf`: the perf map (H13e), which names each block for `perf`.
//! - `small`: the heap of the threads that run vCPUs, on huge pages.
//! - `seat`: the context of a CPU at a fixed address, which another thread
//!   kicks through its budget (H10c).
//! - The trampoline here (H4): `enter` saves the registers that the System V
//!   ABI keeps, loads the context, and jumps to a block. A block leaves by a
//!   jump to the common exit, which restores them and returns the exit code.
//!
//! What a block returns: `DONE` after its last operation, with its outputs
//! in the state; `BUDGET` when the budget of the context did not hold its
//! instructions (H10), with nothing done; `CHAIN` and `LOOKUP` after its
//! last operation, when it found no code to go on to (H5, H6); `TRAPPED`
//! after its last operation, when the thunk also ran the instruction after
//! it that the owner runs (`TERMINAL`, card T3-D2); and any other value that
//! the thunk returned, with the words of the leave in the frame.
//! `Context::block` names the block that left, for every value but `LOOKUP`.
//!
//! Chaining (H5): the exit of a block to a constant target in its page is a
//! jump that starts at a stub, which leaves with `CHAIN` and the index of
//! the exit. The owner finds the target and links the jump to its code
//! (`link`). The JIT keeps the jumps that were linked to each block
//! (`links`), and `unlink_to` and `unlink_all` set them back to their
//! stubs. Each of these is one store of four bytes inside eight aligned
//! bytes (`Jit::align_jumps`, card #3130).
//! `retire_links` and `unlink_some` do the work of `unlink_all` a
//! few links at a time, for an owner whose blocks stay whole until each is
//! unlinked by itself (`drop_links`, card #2967). Every other
//! exit looks its target up in the jump cache of the CPU (H6): an entry is
//! the virtual PC, the key of the context and the code, in sets of two by the
//! PC. A miss of a block whose `Chain::serve` is set first calls the thunk
//! with `JUMP`: an owner that has the code of the target compiled returns
//! its address, fills the entry (`fill_shared`), and the run goes on without
//! leaving compiled code (card J10). Otherwise the miss leaves with
//! `LOOKUP`, and the owner fills the entry (`fill`). The key of an entry
//! holds the address space (`set_jump_space`, the ASID), so that an owner
//! can keep the cache across a change of the translation tables that the
//! ASID tells apart. An entry also holds the size of the guest mapping that
//! its PC was fetched through, so that an invalidation of some pages or of
//! one address space drops the entries that it names and no other
//! (`drop_jump_pages`, `drop_jump_space`, card #2990).
//! When the region is full, the code of the part of it written longest ago
//! is dropped (H13c, card J11), with every link to it and from it, and every
//! entry of the jump cache.
//!
//! Sources read: the Intel 64 and IA-32 Architectures Software Developer's
//! Manual, volume 2, the System V AMD64 ABI, and the Linux man pages of the
//! calls in `region`. No code of another JIT was read.

pub mod asm;
pub mod emit;
mod links;
pub mod perf;
pub mod region;
pub mod seat;
pub mod small;
pub mod tlb;

use asm::{Asm, R12, R13, R14, R15, RBP, RBX, RCX, RDI, RDX, RSI, RSP, Rm};
pub use emit::{
    Atomic, AtomicOp, Chain, Defect, Effect, FlagOperation, FlagTest, LazyCondition, Memory, Next,
    NextPc, Refused, Registers, Shape, Side, StateAccess, ZERO_BYTES, add_flags, sub_flags,
};
use links::{Link, LinkSet};
use region::{Pool, Region};
use std::cell::Cell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

/// The block ran to its end.
pub const DONE: u64 = 0;
/// The budget did not hold the instructions of the block.
pub const BUDGET: u64 = 1;
/// The block ran to its end, at its exit `code - CHAIN`, whose jump is not
/// linked yet.
pub const CHAIN: u64 = 0x10;
/// The block ran to its end, and the jump cache had no entry for the PC.
/// `Context::block` does not name the block.
pub const LOOKUP: u64 = 0x20;
/// The block ran to its end and the jump cache had an entry for the PC,
/// which it did not take (`Chain::verify`).
pub const VERIFY: u64 = 0x30;
/// The block ran to its end, and the thunk ran the instruction after it
/// that its owner runs (`TERMINAL`), without code to go on to.
pub const TRAPPED: u64 = 0x40;
/// A value that the thunk returns for `TERMINAL` below this is an exit
/// code, and at or above it the address of code (card T3-D2).
pub const LOWEST_CODE: u64 = 0x1000;
/// The most exits of a block that can be linked: two at its end, and the
/// side exits of a superblock (card J14).
pub const SITES: usize = 10;

/// The function that runs an operation of a block for its code: `env` is
/// what the context holds, `index` the operation in the low 32 bits and
/// what is asked of it in the high ones (`MISS`, `WATCHED`, `LOGGED`; none:
/// run the operation), `block` the `Chain::tag` of the block that runs, or
/// `Context::block` for a block that does not chain. 0: go on. Anything else: the block leaves with that
/// value.
pub type Thunk = unsafe extern "sysv64" fn(env: *mut c_void, index: u64, block: *mut c_void) -> u64;

/// The function of a helper call with `Effect::registers` (3e DESIGN.md
/// J13): the words of its arguments in the six argument registers, and
/// the words of its results in RAX and RDX.
pub type RegisterFn = extern "sysv64" fn(u64, u64, u64, u64, u64, u64) -> Words;

/// As `RegisterFn`, with a seventh word on the stack, where the System V
/// convention has it (card #3430).
pub type StackedFn = extern "sysv64" fn(u64, u64, u64, u64, u64, u64, u64) -> Words;

/// The two words that a `RegisterFn` gives: `low` in RAX, `high` in RDX.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Words {
    pub low: u64,
    pub high: u64,
}

/// An inlined load or store missed the fast TLB: run it as the operation,
/// which fills the TLB where H7a lets it.
pub const MISS: u64 = 1 << 32;
/// An inlined store wrote its bytes and found the watch word of its page
/// watched (card S3, `WATCH_BITS`): the owner tells its memory. The address
/// is in the frame. Nothing else happens, and the block goes on. After an
/// inline atomic (`emit::Atomic`) its operands and its result are in the frame
/// too: the owner sees there whether a compare wrote.
pub const WATCHED: u64 = 2 << 32;
/// The bits of a watch word that an inlined store tests after its write:
/// `vmlab_hv_tcg::WATCHED`, the code watch (card S3) and the GPU model's
/// (phase asahi GZ10b). One `test byte` takes them both, as it took the
/// code bit alone.
pub const WATCH_BITS: u8 = 3;
/// An inlined load or store hit, in a block compiled for a CPU that keeps
/// its accesses (`Memory::Logged`): the address, and the value of a store,
/// are in the frame, and the value of a load is in its result word. The
/// owner keeps the access. The block goes on. After an inline atomic
/// (`emit::Atomic`) its operands and its result are in the frame, and it is a
/// read and, where it wrote, a write.
pub const LOGGED: u64 = 4 << 32;
/// A miss of the jump cache, in a block whose `Chain::serve` is set: the PC
/// of the state is the target, and every output of the block is written.
/// The low 32 bits are the key of the block that asks (`Chain::key`), not an
/// operation, and `block` is null: one piece of code asks for all blocks
/// (card #3133). The thunk returns the address
/// of the code to go on to, or 0, and the block then leaves with `LOOKUP`.
pub const JUMP: u64 = 8 << 32;
/// The end of a block whose `Chain::terminal` is set, before the
/// instruction that its owner runs (card T3-D2): every output of the block
/// is written, and the PC of the state is that instruction. The low 32
/// bits are 0. The thunk returns 0, and the block leaves with `DONE` and
/// the owner runs the instruction; or `TRAPPED`, which it leaves with,
/// when the owner ran the instruction and the run cannot go on; or the
/// address of the code of the next block, which the run goes on to.
pub const TERMINAL: u64 = 16 << 32;
/// An inline atomic (`emit::Atomic`) ran while `Context::waiters` was not 0:
/// the owner wakes the CPUs that wait. Nothing is in the frame, and the block
/// goes on. A compare that wrote nothing asks it too.
pub const WAITED: u64 = 32 << 32;

/// What compiled code reads through R13.
#[repr(C)]
pub struct Context {
    /// Instructions left. A block takes its count at its head.
    pub budget: i64,
    pub thunk: Thunk,
    pub env: *mut c_void,
    /// The block that left: a block that chains stores its `Chain::tag` here
    /// as it leaves.
    pub block: *mut c_void,
    /// The jump cache of the JIT that runs the code.
    pub jump: *const JumpSet,
    /// Exits through a jump of `CHAIN`, linked or not, and hits of the jump
    /// cache. Compiled code counts them with `Jit::counting`.
    pub chained: u64,
    pub hits: u64,
    /// The generation of the jump cache and its address space, which every
    /// key of an entry holds added to it: `clear_jumps` moves the
    /// generation, and every entry is then a miss, and `set_jump_space`
    /// the space, whose entries are then misses until it comes back.
    pub jump_generation: u64,
    /// The read and the write table of the fast TLB for the level of the
    /// blocks that run (`tlb::FastTlb::table`), or `tlb::EMPTY_TABLE`, which
    /// `Jit::context` puts here. The thunk may change them while the code
    /// runs. A chained block has the context of the block before it, and so
    /// its level.
    pub reads: *const tlb::Entry,
    pub writes: *const tlb::Entry,
    /// The loads and stores that the code makes inline (H7), with
    /// `Jit::counting`: the head of a block adds those of its block, so a block that leaves before its end
    /// counts all of them.
    pub accesses: u64,
    /// The instructions that the head of a superblock took from the budget
    /// and that a side exit of it did not run (card J14). They stay taken
    /// from the budget, so that the head of a block after it in a run of
    /// one block leaves as it would, and the owner counts them apart.
    pub refund: u64,
    /// The read and the write table of the fast TLB for the lower level
    /// (`tlb::FastTlb::table` of level 0), or `tlb::EMPTY_TABLE`: what a
    /// load or a store whose `aux` has `emit::USER_ACCESS` looks up, an
    /// access made with the rights of the lower level whatever the level
    /// of the block (`LDTR` and `STTR` of aarch64). At the lower level they
    /// are `reads` and `writes`. The thunk may change them as it changes
    /// those.
    pub user_reads: *const tlb::Entry,
    pub user_writes: *const tlb::Entry,
    /// What the place of a PC in the jump cache is mixed with in the address
    /// space of now (`Jit::spread_jump_spaces`, card #3048). It changes
    /// with `jump_generation` (`Jit::tag_context`).
    pub jump_salt: u64,
    /// The count of the CPUs that wait for a write of another one (`WFE` of
    /// aarch64), which an inline atomic reads after its write
    /// (`emit::Atomic`): when it is not 0, the code asks the thunk to wake
    /// them (`WAITED`). Never null: `NO_WAITERS` for an owner without such
    /// waits.
    pub waiters: *const AtomicUsize,
}

/// The count of an owner whose CPUs never wait (`Context::waiters`).
pub static NO_WAITERS: AtomicUsize = AtomicUsize::new(0);

pub(crate) const CONTEXT_BUDGET: i32 = 0;
pub(crate) const CONTEXT_THUNK: i32 = 8;
pub(crate) const CONTEXT_ENV: i32 = 16;
pub(crate) const CONTEXT_BLOCK: i32 = 24;
pub(crate) const CONTEXT_JUMP: i32 = 32;
pub(crate) const CONTEXT_CHAINED: i32 = 40;
pub(crate) const CONTEXT_HITS: i32 = 48;
pub(crate) const CONTEXT_JUMP_GENERATION: i32 = 56;
pub(crate) const CONTEXT_READS: i32 = 64;
pub(crate) const CONTEXT_WRITES: i32 = 72;
pub(crate) const CONTEXT_ACCESSES: i32 = 80;
pub(crate) const CONTEXT_REFUND: i32 = 88;
pub(crate) const CONTEXT_USER_READS: i32 = 96;
pub(crate) const CONTEXT_USER_WRITES: i32 = 104;
pub(crate) const CONTEXT_JUMP_SALT: i32 = 112;
pub(crate) const CONTEXT_WAITERS: i32 = 120;

const _: () = {
    assert!(std::mem::offset_of!(Context, jump_generation) == CONTEXT_JUMP_GENERATION as usize);
    assert!(std::mem::offset_of!(Context, reads) == CONTEXT_READS as usize);
    assert!(std::mem::offset_of!(Context, writes) == CONTEXT_WRITES as usize);
    assert!(std::mem::offset_of!(Context, accesses) == CONTEXT_ACCESSES as usize);
    assert!(std::mem::offset_of!(Context, refund) == CONTEXT_REFUND as usize);
    assert!(std::mem::offset_of!(Context, user_reads) == CONTEXT_USER_READS as usize);
    assert!(std::mem::offset_of!(Context, user_writes) == CONTEXT_USER_WRITES as usize);
    assert!(std::mem::offset_of!(Context, jump_salt) == CONTEXT_JUMP_SALT as usize);
    assert!(std::mem::offset_of!(Context, waiters) == CONTEXT_WAITERS as usize);
};

/// One entry of the jump cache (H6): the key is that of the context plus
/// the generation of the cache and the address space when it was filled.
/// An empty entry has the key 0, which no context has.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JumpEntry {
    pub pc: u64,
    pub key: u64,
    pub code: u64,
    /// The physical address that `pc` was fetched from in the bits from 8,
    /// or 0 where the owner does not say (`Jit::take_back`). In the bits
    /// below, log2 of the size of the guest mapping that it was fetched
    /// through, or `SPAN_UNKNOWN`: an invalidation of any page of the mapping
    /// drops the entry (`Jit::drop_jump_pages`).
    from: u64,
}

impl JumpEntry {
    const EMPTY: Self = Self {
        pc: u64::MAX,
        key: 0,
        code: 0,
        from: 0,
    };

    fn new(pc: u64, key: u64, span: u8, phys: u64, code: u64) -> Self {
        debug_assert!(phys >> 56 == 0);
        Self {
            pc,
            key,
            code,
            from: phys << 8 | u64::from(span),
        }
    }

    /// The mapping that the PC was fetched through (`jump_mapping`).
    #[inline]
    fn mapping(&self) -> (u64, u32) {
        jump_mapping(self.pc, self.from & 0xff)
    }

    /// The physical address that the PC was fetched from, or 0.
    #[inline]
    fn phys(&self) -> u64 {
        self.from >> 8
    }

    /// The entry was filled in the generation `generation` and not dropped
    /// since.
    #[inline]
    fn of_generation(&self, generation: u64) -> bool {
        self.key & (JUMP_GENERATIONS | JUMP_DROPPED) == generation
    }
}

/// The places of the jump cache for one `jump_index`, in one line of the
/// host's cache: the entry that was used last is the first (`emit::probe`).
#[repr(C, align(64))]
pub struct JumpSet([Cell<JumpEntry>; JUMP_WAYS]);

/// A step of the generation of the jump cache. A key of a context uses the
/// bits below 32, and the address space the bits 32 to 48,
/// so a generation never meets them.
const JUMP_GENERATION_STEP: u64 = 1 << (JUMP_SPACE_SHIFT + JUMP_SPACE_BITS);
/// The bits of the number of an address space (`JumpSpaces`).
const JUMP_SPACE_BITS: u32 = 17;
/// Where the address space sits in the key of an entry.
const JUMP_SPACE_SHIFT: u32 = 32;
/// The bits of a key that hold the generation.
const JUMP_GENERATIONS: u64 = (1 << 62) - JUMP_GENERATION_STEP;
/// The bit of a key that says that an invalidation dropped the entry. The key
/// of a context has it never, so the entry does not hit, and `Jit::take_back`
/// still finds its block.
const JUMP_DROPPED: u64 = 1 << 63;
/// The generation after which the cache is emptied and starts again.
const JUMP_GENERATION_LAST: u64 = JUMP_GENERATIONS;

/// The sets of the jump cache, a power of two. With 4,096 places of one entry
/// a boot of macOS found the code of another PC in the place in 60 % of its
/// misses, and that of the same PC in another address space in 21 % (card
/// #3048), and with 16,384 in 36 % of those of a login. Two entries for each
/// place answer more than twice the places do (macos-m1 card #3866).
pub const JUMP_SETS: usize = 32768;
/// The entries of a set.
pub const JUMP_WAYS: usize = 2;
/// The entries of the jump cache: 2 MiB, one huge page (`small::Table`).
pub const JUMP_ENTRIES: usize = JUMP_SETS * JUMP_WAYS;
/// The sets of the jump cache that the PCs of one 4 KiB page take
/// (`jump_index` drops the low two bits).
const PAGE_JUMPS: usize = (1 << 12) >> 2;
const _: () = assert!(PAGE_JUMPS <= JUMP_SETS);
/// log2 of the size of a `JumpSet`.
pub(crate) const JUMP_SHIFT: u8 = 6;
/// The size of a `JumpEntry`.
pub(crate) const JUMP_ENTRY: i32 = 32;
const _: () = assert!(size_of::<JumpSet>() == 1 << JUMP_SHIFT);
const _: () = assert!(size_of::<JumpEntry>() == JUMP_ENTRY as usize);

/// The set of the jump cache for `pc` under the salt `salt`
/// (`Context::jump_salt`).
#[inline]
pub fn jump_index(pc: u64, salt: u64) -> usize {
    ((pc >> 2) ^ (salt >> JUMP_SHIFT)) as usize & (JUMP_SETS - 1)
}

/// The salt of the address space with the number `number`: spread over all
/// places, so that the spaces that run after each other share few of them. It
/// is in bytes of the jump cache, as compiled code computes the place.
#[inline]
fn jump_salt(number: u32) -> u64 {
    let place = number.wrapping_mul(0x9e37_79b1) >> (u32::BITS - JUMP_SETS.trailing_zeros());
    u64::from(place) << JUMP_SHIFT
}

/// The span of an entry whose mapping the owner does not know: every
/// invalidation of a page drops it.
pub const SPAN_UNKNOWN: u8 = u8::MAX;
/// The bits of a page number of 4 KiB that an invalidation of a page names:
/// the address bits 55 to 12. Above them sit the tag and the sign.
const JUMP_PAGE_BITS: u32 = 44;
const JUMP_PAGES: u64 = (1 << JUMP_PAGE_BITS) - 1;

/// The mapping of an entry of the jump cache with the PC `pc` and the span
/// `span`: its number among the mappings of its size, and the bits of a
/// page number inside it.
#[inline]
fn jump_mapping(pc: u64, span: u64) -> (u64, u32) {
    let within = span.wrapping_sub(12).min(u64::from(JUMP_PAGE_BITS)) as u32;
    ((pc >> 12 & JUMP_PAGES) >> within, within)
}

/// The parts of the jump cache that `JumpFilter` tells apart, and the sets
/// of one: those of the PCs of one page in one address space.
const PARTS: usize = 32;
const PART: usize = JUMP_SETS / PARTS;
const _: () = assert!(PART >= PAGE_JUMPS);

/// The counts of `JumpFilter`, a power of two.
const FILTER_PLACES: usize = 1 << 14;

/// Which mappings the jump cache holds entries of: most invalidations name a
/// page of data, and look at no entry. One that names a page of code looks at
/// the parts of the cache that got entries of it (card #3048). The counts
/// are of the entries of the generation of now, so that an entry that
/// another one replaced leaves nothing behind. Mappings can share a count,
/// and then more is looked at than must.
struct JumpFilter {
    /// For each place of a mapping, the generation that it counts (the bits
    /// `JUMP_GENERATIONS`; another one counts nothing), so that an emptying
    /// writes none of them. Below it how many entries there are in the low
    /// `COUNT_BITS`, and above them a bit for each part that got one since there
    /// was none.
    counts: Box<[Cell<u64>]>,
    /// The generation of now.
    generation: Cell<u64>,
    /// The sizes of the mappings: bit `n` for one of `1 << n` pages.
    sizes: Cell<u64>,
}

/// The bits of a count of entries (`JumpFilter::counts`).
const COUNT_BITS: u32 = 17;
const _: () = assert!(JUMP_ENTRIES < 1 << COUNT_BITS && PARTS == 32);
const _: () = assert!(1 << (COUNT_BITS as usize + PARTS) <= JUMP_GENERATION_STEP);

impl JumpFilter {
    fn new() -> Self {
        Self {
            counts: (0..FILTER_PLACES).map(|_| Cell::new(0)).collect(),
            generation: Cell::new(JUMP_GENERATION_STEP),
            sizes: Cell::new(0),
        }
    }

    /// The count of the mapping `number` of `1 << within` pages, and what it
    /// holds now.
    #[inline]
    fn count(&self, number: u64, within: u32) -> (&Cell<u64>, u64) {
        let mixed = number ^ number >> 14 ^ number >> 28 ^ u64::from(within) << 5;
        let place = &self.counts[mixed as usize % FILTER_PLACES];
        let count = place.get();
        if count & JUMP_GENERATIONS == self.generation.get() {
            (place, count)
        } else {
            (place, self.generation.get())
        }
    }

    /// The set `index` of the jump cache gets `entry`.
    #[inline]
    fn note(&self, index: usize, entry: &JumpEntry) {
        let (number, within) = entry.mapping();
        self.sizes.set(self.sizes.get() | 1 << within);
        let (place, count) = self.count(number, within);
        place.set((count + 1) | 1 << (COUNT_BITS as usize + index / PART));
    }

    /// `entry`, which `note` counted, leaves the jump cache. One of a
    /// generation before, or one that was dropped, is not counted.
    #[inline]
    fn forget(&self, entry: &JumpEntry) {
        if !entry.of_generation(self.generation.get()) {
            return;
        }
        let (number, within) = entry.mapping();
        let (place, count) = self.count(number, within);
        let left = count - 1;
        let none = left & ((1 << COUNT_BITS) - 1) == 0;
        place.set(if none { 0 } else { left });
    }

    /// The jump cache holds nothing, and starts `generation`. `again`: the
    /// generations started again.
    #[inline]
    fn clear(&self, generation: u64, again: bool) {
        if again {
            for count in &self.counts {
                count.set(0);
            }
        }
        self.generation.set(generation);
        self.sizes.set(0);
    }

    /// The parts of the jump cache that may hold an entry of a mapping that
    /// holds one of the `count` pages from `page`, a bit for each.
    fn parts(&self, page: u64, count: u64) -> u32 {
        if count == 0 {
            return 0;
        }
        let mut sizes = self.sizes.get();
        let mut parts = 0;
        while sizes != 0 {
            let within = sizes.trailing_zeros();
            sizes &= sizes - 1;
            let last = ((page & ((1 << within) - 1)) + count - 1) >> within;
            // A look at all entries costs less than that many counts.
            if last >= JUMP_ENTRIES as u64 / 8 {
                return u32::MAX;
            }
            for n in 0..=last {
                let number = ((page >> within) + n) & (JUMP_PAGES >> within);
                parts |= (self.count(number, within).1 >> COUNT_BITS) as u32;
            }
        }
        parts
    }
}

/// The invalidations that dropped a part of the jump cache
/// (`Jit::drop_jump_pages`, `Jit::drop_jump_space`): how many named pages, how
/// many of those looked at entries, the entries that went then, and how
/// many named an address space.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct JumpDrops {
    pub asked: u64,
    pub looks: u64,
    pub dropped: u64,
    pub spaces: u64,
}

/// The sets and the ways of `JumpSpaces::numbers`.
const SPACE_SETS: usize = 1 << 10;
const SPACE_WAYS: usize = 4;

/// The spaces of one set, each with its number.
type SpaceSet = [Cell<(u64, u32)>; SPACE_WAYS];

/// The numbers of the address spaces in the keys of the jump cache. A space
/// that is dropped gets a new number, and its entries of before never hit
/// again: no look at the entries (card #2990).
struct JumpSpaces {
    /// The number of each space that the owner named last, beside its name:
    /// 64 KiB. A space that lost its place gets a new number, as one that was
    /// dropped does. The number 0 is none.
    numbers: Box<[SpaceSet]>,
    /// The next number that no entry has.
    next: Cell<u32>,
    /// The space of now, as the owner names it.
    now: Cell<u64>,
}

impl JumpSpaces {
    fn new() -> Self {
        let spaces = Self {
            numbers: (0..SPACE_SETS)
                .map(|_| [const { Cell::new((0, 0)) }; SPACE_WAYS])
                .collect(),
            next: Cell::new(1),
            now: Cell::new(0),
        };
        spaces.number(0);
        spaces
    }

    /// The places that the number of `space` can be in.
    #[inline]
    fn places(&self, space: u64) -> &[Cell<(u64, u32)>; SPACE_WAYS] {
        let mixed = space.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        &self.numbers[(mixed >> (u64::BITS - SPACE_SETS.trailing_zeros())) as usize]
    }

    /// The number of `space`, a new one when it has none. `None`: no number
    /// is left.
    #[inline]
    fn number(&self, space: u64) -> Option<u32> {
        let places = self.places(space);
        let found = places
            .iter()
            .map(Cell::get)
            .find(|at| *at == (space, at.1) && at.1 != 0);
        if let Some((_, number)) = found {
            return Some(number);
        }
        let next = self.next.get();
        if next >> JUMP_SPACE_BITS != 0 {
            return None;
        }
        self.next.set(next + 1);
        // The one that came first goes.
        for way in (1..SPACE_WAYS).rev() {
            places[way].set(places[way - 1].get());
        }
        places[0].set((space, next));
        Some(next)
    }

    /// `space` has no number from now on.
    fn forget(&self, space: u64) {
        for place in self.places(space) {
            if place.get().0 == space {
                place.set((0, 0));
            }
        }
    }

    /// No space has a number, and all are free.
    fn restart(&self) {
        for place in self.numbers.iter().flatten() {
            place.set((0, 0));
        }
        self.next.set(1);
    }
}

/// The instructions of the host that the emitter may use beyond x86-64.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Features {
    pub lzcnt: bool,
    pub bmi1: bool,
    pub popcnt: bool,
}

impl Features {
    pub fn host() -> Self {
        Self {
            lzcnt: std::arch::is_x86_feature_detected!("lzcnt"),
            bmi1: std::arch::is_x86_feature_detected!("bmi1"),
            popcnt: std::arch::is_x86_feature_detected!("popcnt"),
        }
    }
}

/// The code of one block: where it runs, the generation of the region
/// that it belongs to, and its exits that can be linked: the offset of the
/// jump and of its stub from `address`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub address: u64,
    pub generation: u64,
    pub bytes: u32,
    pub sites: [(u32, u32); SITES],
    pub site_count: u8,
}

/// Counts of the JIT, for the bench rows and the debug log.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub compiled: u64,
    pub refused: u64,
    pub bytes: u64,
    /// Drops of the code of the part of a full region written longest ago
    /// (H13c).
    pub resets: u64,
    /// Drops of the region for a change of `Memory` (`set_memory`).
    pub memory_resets: u64,
    pub compile_ns: u64,
    /// Jumps linked, jumps set back to their stubs, and entries of the
    /// jump cache filled.
    pub links: u64,
    pub unlinks: u64,
    pub fills: u64,
    /// Times the jump cache was emptied.
    pub clears: u64,
    /// Changes of the address space of the jump cache (`set_jump_space`).
    pub spaces: u64,
    /// Drops of the entries of one page of the jump cache
    /// (`drop_jump_page`), and the entries that they dropped.
    pub page_drops: u64,
    pub page_dropped: u64,
    /// Comparisons compiled as host flags that the next operation reads
    /// (H8a), and lazy conditions compiled inline (H8c).
    pub fused: u64,
    pub lazy: u64,
    /// Jumps compiled that can be linked, those whose displacement is not
    /// inside eight aligned bytes (`asm::inside_eight`), and the bytes that
    /// the alignment added to the code (`Jit::align_jumps`).
    pub linkable: u64,
    pub crossing: u64,
    pub padding: u64,
    /// The guest instructions of the blocks compiled, and the bytes of their
    /// hot code by `HOT_PARTS` (card #3133): the code without the stubs.
    pub guest: u64,
    pub hot: [u64; HOT_PARTS.len()],
}

/// The parts of the hot code of a block, as `Stats::hot` counts them: the
/// head, the inline loads and stores, the operations of one word, those of
/// two words, the calls and the guards, the outputs written to the state,
/// the next PC with the jumps that can be linked, and the lookup in the jump
/// cache.
pub const HOT_PARTS: [&str; 9] = [
    "head",
    "loads",
    "stores",
    "one word",
    "two words",
    "calls and guards",
    "write-back",
    "next PC",
    "jump cache",
];

/// Whether `VMLAB_HV_JIT_ALIGN` leaves the alignment of the jumps that can
/// be linked on: `0`, `off` and `false` give the code as it was before card
/// #3130, for a measurement before and after.
fn align_jumps_from_environment() -> bool {
    !matches!(
        std::env::var("VMLAB_HV_JIT_ALIGN").as_deref(),
        Ok("0" | "off" | "false")
    )
}

/// Whether `VMLAB_HV_JIT_COUNTS` asks compiled code to count
/// (`Jit::counting`): `1`, `on` or `true`. The tests of this crate always ask.
fn counting_from_environment() -> bool {
    cfg!(test)
        || matches!(
            std::env::var("VMLAB_HV_JIT_COUNTS").as_deref(),
            Ok("1" | "on" | "true")
        )
}

/// The default size of the code region of one CPU (H13b). 256 MiB holds
/// the code that a Debian boot compiles the first time, so it drops a part
/// once at most (3e DESIGN.md T3-D3). The memfd keeps each page that it
/// wrote: up to this much host memory for each vCPU.
pub const REGION_BYTES: usize = 256 << 20;

type Enter = unsafe extern "sysv64" fn(*mut Context, u64, *mut u128, *mut u64) -> u64;

/// The code at the front of a region: the way in, and what all blocks share.
#[derive(Clone, Copy)]
struct Trampoline {
    enter: Enter,
    common: emit::Common,
    /// Its address and its length.
    place: (u64, u64),
}

impl Trampoline {
    /// Write it into the empty `region`, and seal it there.
    fn put(region: &mut Region) -> std::io::Result<Self> {
        // enter(context, code, slots, frame): RDI, RSI, RDX, RCX.
        let mut asm = Asm::new();
        let saved = [RBX, RBP, R12, R13, R14, R15];
        for reg in saved {
            asm.push(reg);
        }
        // Six pushes over the return address: RSP is 8 past a multiple of
        // 16. The body runs at a multiple of 16.
        asm.alu_imm(asm::Alu::Sub, Rm::Reg(RSP), 8);
        asm.mov(R13, Rm::Reg(RDI));
        asm.mov(R15, Rm::Reg(RDX));
        asm.mov(R14, Rm::Reg(RCX));
        asm.jmp_reg(RSI);
        let exit = asm.label();
        asm.bind(exit);
        asm.alu_imm(asm::Alu::Add, Rm::Reg(RSP), 8);
        for reg in saved.iter().rev() {
            asm.pop(*reg);
        }
        asm.ret();
        // The lookups in the jump cache, by `emit::lookup_index`.
        let lookups = [false, true].map(|counting| {
            [false, true].map(|serve| {
                let start = asm.label();
                asm.bind(start);
                emit::lookup(&mut asm, exit, serve, counting);
                start
            })
        });
        let len = asm.len();
        let base = region
            .next(len)
            .ok_or_else(|| std::io::Error::other("the code region has no room"))?;
        let at = |label| base + asm.position(label).unwrap_or(0) as u64;
        let common = emit::Common {
            exit: at(exit),
            lookups: [
                at(lookups[0][0]),
                at(lookups[0][1]),
                at(lookups[1][0]),
                at(lookups[1][1]),
            ],
        };
        let code = asm
            .finish(base)
            .ok_or_else(|| std::io::Error::other("the trampoline does not assemble"))?;
        region.put(base, &code);
        region.seal_floor();
        // SAFETY: `base` is the start of the code just written to the
        // executable view: a function of the System V ABI with the
        // signature of `Enter`, which returns through the common exit.
        let enter = unsafe { std::mem::transmute::<*const (), Enter>(base as *const ()) };
        Ok(Self {
            enter,
            common,
            place: (base, len as u64),
        })
    }
}

/// The linked jumps of a shared region (macos-m1 card #3194). The links into
/// a part are behind a lock of their own. A link is made under the lock of the
/// part that it leads into, after a look that the code of both blocks is
/// current (L2 of card #3124), and the owner that drops a part moves its
/// generation before it takes that lock to cut them (`Shared::drop_code`). So
/// a link is cut with the others or is not made.
struct SharedLinks {
    sets: Box<[Mutex<LinkSet>]>,
    /// The links that were cut, ever.
    cut: AtomicU64,
}

impl SharedLinks {
    fn new(parts: usize) -> Self {
        Self {
            sets: (0..parts).map(|_| Mutex::default()).collect(),
            cut: AtomicU64::new(0),
        }
    }

    fn set(&self, part: usize) -> MutexGuard<'_, LinkSet> {
        self.sets[part].lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether `link` is a link now, as `Jit::leads`.
    fn leads(pool: &Pool, link: &Link) -> bool {
        pool.generation_of(link.jump) == Some(link.generation)
            && i64::from(pool.displacement(link.jump + 1))
                == link.target.wrapping_sub(link.jump + 5) as i64
    }

    /// `Jit::link`. `None`: it is no link. Else whether it is a new one.
    fn link(&self, pool: &Pool, link: Link, to: &Entry) -> Option<bool> {
        // A jump over the border of eight bytes cannot be changed while
        // another CPU runs it (L1).
        if !asm::inside_eight(link.jump + 1) {
            return None;
        }
        let mut set = self.set(pool.part_of(link.target)?);
        if pool.generation_of(link.target) != Some(to.generation)
            || pool.generation_of(link.jump) != Some(link.generation)
        {
            return None;
        }
        if Self::leads(pool, &link) {
            return Some(false);
        }
        set.push(link);
        // SAFETY: the place is that of a jump (`Entry::sites`), looked at
        // above. Its part was current just now, and is not given back before
        // this CPU comes to a quiet point (the promise of `Shared::give`).
        unsafe { pool.patch(link.jump + 1, displacement(link.jump, link.target)) };
        Some(true)
    }

    /// Set every jump that is linked into the part `part` back to its stub.
    /// The code of the part is current no more.
    fn cut(&self, pool: &Pool, part: usize) {
        let mut cut = 0;
        self.set(part).take_all(|link| {
            if Self::leads(pool, link) {
                // SAFETY: as in `link`.
                unsafe { pool.patch(link.jump + 1, displacement(link.jump, link.stub)) };
                cut += 1;
            }
        });
        self.cut.fetch_add(cut, Ordering::Relaxed);
    }
}

/// The displacement of the `jmp rel32` at `jump` that goes to `target`.
fn displacement(jump: u64, target: u64) -> i32 {
    i32::try_from(target.wrapping_sub(jump + 5) as i64).expect("a jump inside the region")
}

/// The code memory that the JITs of several CPUs share (macos-m1 card #3145):
/// one region with one trampoline. Each JIT writes into parts of its own.
pub struct Shared {
    pool: Arc<Pool>,
    links: Arc<SharedLinks>,
    entry: Trampoline,
    features: Features,
    memory: Memory,
}

impl Shared {
    /// A region of `bytes` for `cpus` JITs, whose code reaches memory as
    /// `memory` says. A jump reaches 2 GiB, so it is no larger.
    pub fn new(bytes: usize, cpus: usize, memory: Memory) -> std::io::Result<Self> {
        let bytes = bytes.min(1 << 31);
        let mut region = Region::to_share(bytes, 8 * cpus.max(1))?;
        let entry = Trampoline::put(&mut region)?;
        // Four parts for each CPU, as they can all fill theirs at the same
        // time while the host is slow to give a huge page.
        let pool = region.share_with(4 * cpus.max(1), small::reserve());
        Ok(Self {
            links: Arc::new(SharedLinks::new(pool.parts())),
            pool,
            entry,
            features: Features::host(),
            memory,
        })
    }

    /// The bytes of the region.
    pub fn capacity(&self) -> usize {
        self.pool.size()
    }

    /// The parts that the region has, and those that are free.
    pub fn parts(&self) -> usize {
        self.pool.parts()
    }

    pub fn free_parts(&self) -> usize {
        self.pool.free_parts()
    }

    /// The code of the part `part` is current no more, for every JIT, and no
    /// jump of the code of another part leads into it. A CPU that runs code
    /// meanwhile can have taken such a jump just before. The caller comes to
    /// no quiet point during the call.
    pub fn drop_code(&self, part: usize) {
        self.pool.drop_code(part);
        self.links.cut(&self.pool, part);
    }

    /// The links that `drop_code` cut, ever.
    pub fn links_cut(&self) -> u64 {
        self.links.cut.load(Ordering::Relaxed)
    }

    /// The jump and the target of each link of now, for the tests of an owner:
    /// no CPU links or drops meanwhile.
    pub fn linked(&self) -> Vec<(u64, u64)> {
        let mut linked = Vec::new();
        for part in 0..self.pool.parts() {
            let set = self.links.set(part);
            let now = set.entries().filter(|l| SharedLinks::leads(&self.pool, l));
            linked.extend(now.map(|link| (link.jump, link.target)));
        }
        linked
    }

    /// The generation of the code at `address`.
    pub fn generation_of(&self, address: u64) -> Option<u64> {
        self.pool.generation_of(address)
    }

    /// Give back a dropped part for new code. `poison`: `Pool::give`.
    ///
    /// # Safety
    /// No CPU runs code of the part or holds an address in it, and no JIT
    /// writes into it.
    pub unsafe fn give(&self, part: usize, poison: bool) {
        // SAFETY: the caller's promise.
        unsafe { self.pool.give(part, poison) };
    }

    /// Drop all code.
    ///
    /// # Safety
    /// No CPU runs code of the region or holds an address in it, and each JIT
    /// of it is renewed (`Jit::renew`) before it is used again.
    pub unsafe fn empty(&self) {
        for part in 0..self.pool.parts() {
            self.links.set(part).clear();
        }
        // SAFETY: the caller's promise.
        unsafe { self.pool.empty() };
    }
}

const MEMBARRIER_CMD_PRIVATE_EXPEDITED_SYNC_CORE: libc::c_int = 1 << 5;
const MEMBARRIER_CMD_REGISTER_PRIVATE_EXPEDITED_SYNC_CORE: libc::c_int = 1 << 6;

fn membarrier(command: libc::c_int) -> bool {
    // SAFETY: the commands take no pointer.
    unsafe { libc::syscall(libc::SYS_membarrier, command, 0, 0) == 0 }
}

/// Ask the kernel for `serialize_all`. `false`: the host has none.
pub fn register_serialize_all() -> bool {
    membarrier(MEMBARRIER_CMD_REGISTER_PRIVATE_EXPEDITED_SYNC_CORE)
}

/// `serialize` in every thread of the process that runs: when this returns,
/// each ran a serializing instruction since the call, or runs one before its
/// next instruction. `false`: the kernel did not do it
/// (`register_serialize_all`).
pub fn serialize_all() -> bool {
    membarrier(MEMBARRIER_CMD_PRIVATE_EXPEDITED_SYNC_CORE)
}

/// Make the CPU forget what it read ahead of the instructions to come: bytes
/// that another CPU wrote before are the ones that run after this (macos-m1
/// card #3124, D5; AMD64 Architecture Programmer's Manual, volume 2, section
/// 7.6.1). `CPUID` is a serializing instruction.
pub fn serialize() {
    std::hint::black_box(std::arch::x86_64::__cpuid(0));
}

/// The JIT of one CPU: its code region, the trampoline at the front of it,
/// the jumps linked to each block, the jump cache, and its counts.
pub struct Jit {
    region: Region,
    enter: Enter,
    common: emit::Common,
    features: Features,
    /// The linked jumps, by the part of the region that they lead into.
    links: Box<[LinkSet]>,
    /// In a shared region, the linked jumps of all JITs in place of `links`.
    shared: Option<Arc<SharedLinks>>,
    /// The links that `retire_links` found, as far as `unlink_some` has not
    /// cut them yet, and the first part that may have any.
    retired: Box<[LinkSet]>,
    retired_part: usize,
    /// The jump cache. Compiled code reads it, and the thunk of a run fills
    /// it while the run holds the JIT shared (`fill_shared`).
    jump: small::Table<JumpSet>,
    /// Cells, so that the thunk of a run that serves the last instruction
    /// of a block can change the translation (`clear_jumps_shared`,
    /// `set_jump_space_shared`, card T3-D2).
    jump_generation: Cell<u64>,
    /// The first generation whose entries still name code that holds: the one
    /// that `clear_jumps` began last.
    jump_code: Cell<u64>,
    /// The address space of the entries that are filled and hit from now
    /// on, in its place in the key.
    jump_space: Cell<u64>,
    jump_spaces: JumpSpaces,
    /// The salt of the places of `jump_space`, 0 while `spread` is off.
    jump_salt: Cell<u64>,
    spread: bool,
    /// What the jump cache may hold, and what was dropped from it a part at
    /// a time.
    jump_filter: JumpFilter,
    jump_drops: Cell<JumpDrops>,
    defect: Defect,
    /// The address and the length of the trampoline.
    trampoline: (u64, u64),
    /// Each block is named in the perf map (H13e).
    perf_map: bool,
    /// How the code in the region reaches memory (H7, `set_memory`).
    memory: Memory,
    /// `take_full`.
    full: bool,
    /// Compile comparisons as host flags and lazy conditions inline (H8).
    /// Off: every comparison is a `setcc`, and every lazy condition a call,
    /// as card J1 made them. For measurements before and after.
    pub host_flags: bool,
    /// Keep the displacement of each jump that can be linked inside eight
    /// aligned bytes (card #3130). On unless `VMLAB_HV_JIT_ALIGN` turns it
    /// off.
    pub align_jumps: bool,
    /// The blocks compiled from now on count their inline accesses, their
    /// jumps to the next block and their hits of the jump cache
    /// (`Context::accesses`, `chained` and `hits`, card #3133). Off unless
    /// `VMLAB_HV_JIT_COUNTS` turns it on: the counts then stay 0.
    pub counting: bool,
    pub stats: Stats,
    /// The buffers of the emitter, kept from one block to the next (3e
    /// DESIGN.md J11).
    scratch: emit::Scratch,
}

impl Jit {
    pub fn new() -> std::io::Result<Self> {
        Self::with_capacity(REGION_BYTES)
    }

    /// What decides how a block is compiled beside its shape and the features
    /// of the host, as bits: two JITs of a shared region whose bits are the
    /// same make the same code.
    pub fn form(&self) -> u8 {
        u8::from(self.host_flags)
            | u8::from(self.align_jumps) << 1
            | u8::from(self.counting) << 2
            | u8::from(self.defect != Defect::None) << 3
    }

    /// The bytes of the code region.
    pub fn capacity(&self) -> usize {
        self.region.size()
    }

    pub fn with_capacity(bytes: usize) -> std::io::Result<Self> {
        Self::with_features(bytes, Features::host())
    }

    /// A JIT that emits only what `features` allows, for the tests of the
    /// forms that a host lacks.
    pub fn with_features(bytes: usize, features: Features) -> std::io::Result<Self> {
        let mut region = Region::new(bytes)?;
        let entry = Trampoline::put(&mut region)?;
        Ok(Self::on(region, entry, features))
    }

    /// A JIT that writes its code into the region of `shared`, where every
    /// other JIT of it can run it, and that runs theirs. It has a jump cache
    /// and counts of its own. Its code reaches memory as `Shared::new` was
    /// told, and it cannot change that (`set_memory`). When no part of the
    /// region is free, `compile` refuses the block, and `take_full` says why.
    pub fn of_shared(shared: &Shared) -> Self {
        let mut jit = Self::on(shared.pool.view(), shared.entry, shared.features);
        jit.memory = shared.memory;
        jit.shared = Some(shared.links.clone());
        jit
    }

    /// Start again after `Shared::empty`: no code of before is current, and
    /// the jump cache is empty.
    pub fn renew(&mut self) {
        self.region.renew();
        for links in self.links.iter_mut().chain(&mut self.retired) {
            links.clear();
        }
        self.clear_jumps();
        self.full = false;
    }

    /// The part of the shared region that this JIT writes into, after it took
    /// one if it had none. `None`: no part is free.
    pub fn open_part(&mut self) -> Option<usize> {
        if self.region.open_part().is_none() {
            self.region.take();
        }
        self.region.open_part()
    }

    /// The part of the shared region that this JIT writes into now.
    pub fn part(&self) -> Option<usize> {
        self.region.open_part()
    }

    /// Whether code that is written now goes into bytes that held other code
    /// before.
    pub fn reused(&self) -> bool {
        self.region.reused()
    }

    /// Write no more code into the part of now.
    pub fn close_part(&mut self) {
        self.region.close();
    }

    /// The parts that this JIT filled or closed since the last call.
    pub fn take_closed(&mut self) -> Vec<usize> {
        self.region.take_closed()
    }

    /// The generation of the code at `address`, which is in the region.
    pub fn generation_of(&self, address: u64) -> Option<u64> {
        self.region.generation_of(address)
    }

    /// The part of the region that the code of `entry` is in.
    pub fn part_of(&self, entry: &Entry) -> Option<usize> {
        self.region.part_of(entry.address)
    }

    /// The part of the region that the code at `address` is in.
    pub fn part_at(&self, address: u64) -> Option<usize> {
        self.region.part_of(address)
    }

    /// Where the region starts: no code of it is before that, and none is
    /// 2 GiB or more after it.
    #[inline]
    pub fn region_start(&self) -> u64 {
        self.region.start()
    }

    /// The generation of the code in each part of the region.
    pub fn part_generations(&self) -> Vec<u64> {
        self.region.part_generations()
    }

    /// Whether the last `compile` refused its block because no part of the
    /// shared region is free, and forget it.
    pub fn take_full(&mut self) -> bool {
        std::mem::take(&mut self.full)
    }

    fn on(region: Region, entry: Trampoline, features: Features) -> Self {
        let parts = region.parts();
        let jump_spaces = JumpSpaces::new();
        let sets = || (0..parts).map(|_| LinkSet::default()).collect();
        Self {
            region,
            enter: entry.enter,
            common: entry.common,
            features,
            links: sets(),
            shared: None,
            retired: sets(),
            retired_part: parts,
            jump: small::Table::new(JUMP_SETS, || {
                JumpSet([const { Cell::new(JumpEntry::EMPTY) }; JUMP_WAYS])
            }),
            jump_generation: Cell::new(JUMP_GENERATION_STEP),
            jump_code: Cell::new(JUMP_GENERATION_STEP),
            jump_space: Cell::new(
                u64::from(jump_spaces.number(0).expect("a number is free")) << JUMP_SPACE_SHIFT,
            ),
            jump_spaces,
            jump_salt: Cell::new(0),
            spread: false,
            jump_filter: JumpFilter::new(),
            jump_drops: Cell::new(JumpDrops::default()),
            defect: Defect::None,
            trampoline: entry.place,
            perf_map: false,
            memory: Memory::Thunk,
            full: false,
            host_flags: true,
            align_jumps: align_jumps_from_environment(),
            counting: counting_from_environment(),
            stats: Stats::default(),
            scratch: emit::Scratch::default(),
        }
    }

    /// How the blocks that are compiled from now on reach memory (H7). A
    /// change drops the code of the region, as a full region does (H13c),
    /// so that no block of the other kind runs or is chained to: a block
    /// that keeps its accesses never reaches one that does not.
    ///
    /// # Panics
    /// When a JIT of a shared region asks for a change.
    pub fn set_memory(&mut self, memory: Memory) {
        if memory != self.memory {
            assert!(
                !self.region.is_shared(),
                "a CPU of a shared region cannot change how its code reaches memory"
            );
            self.region.reset();
            for links in self.links.iter_mut().chain(&mut self.retired) {
                links.clear();
            }
            self.clear_jumps();
            self.memory = memory;
            self.stats.memory_resets += 1;
        }
    }

    /// How the code in the region reaches memory.
    pub fn memory(&self) -> Memory {
        self.memory
    }

    /// A context for code of this JIT, with nothing counted yet.
    #[inline]
    pub fn context(&self, budget: i64, thunk: Thunk, env: *mut c_void) -> Context {
        Context {
            budget,
            thunk,
            env,
            block: std::ptr::null_mut(),
            // `Cell<JumpEntry>` has the layout of `JumpEntry`.
            jump: self.jump.as_ptr(),
            chained: 0,
            hits: 0,
            jump_generation: self.jump_tag(),
            reads: tlb::EMPTY_TABLE.as_ptr(),
            writes: tlb::EMPTY_TABLE.as_ptr(),
            accesses: 0,
            refund: 0,
            user_reads: tlb::EMPTY_TABLE.as_ptr(),
            user_writes: tlb::EMPTY_TABLE.as_ptr(),
            jump_salt: self.jump_salt.get(),
            waiters: &NO_WAITERS,
        }
    }

    /// Give the same PC another place in the jump cache in each address
    /// space (card #3048): the processes of a guest that maps its libraries
    /// at the same address in each of them then keep their entries beside
    /// each other. Not for an owner that calls `drop_jump_page`, which looks
    /// at the places of one page and would have to look at those of every
    /// space.
    pub fn spread_jump_spaces(&mut self) {
        self.clear_jumps();
        self.spread = true;
        self.enter_jump_space(self.jump_spaces.now.get());
    }

    /// Put the generation and the address space of now into the context of a
    /// run that holds the JIT, from its thunk.
    ///
    /// # Safety
    /// `context` is the context of the run, which nothing else reads now.
    #[inline]
    pub unsafe fn tag_context(&self, context: *mut Context) {
        // SAFETY: the caller's promise.
        unsafe {
            (*context).jump_generation = self.jump_tag();
            (*context).jump_salt = self.jump_salt.get();
        }
    }

    /// Link the exit `site` of the code `from` to the code `to` (H5). The
    /// caller checked that `to` holds the block that the exit reaches, in
    /// the same context and the same page. `false`: either is no longer
    /// current, or `from` has no such exit.
    ///
    /// In a shared region the jump is linked for every CPU, and other CPUs
    /// can run it meanwhile. The caller came to no quiet point since `to` was
    /// taken from the store, and every CPU that can go through the jump ran a
    /// serializing instruction since the code of `to` was written, when that
    /// is in a part that was used before (`serialize_all`).
    pub fn link(&mut self, from: &Entry, site: usize, to: &Entry) -> bool {
        if !self.current(from) || !self.current(to) || site >= usize::from(from.site_count) {
            return false;
        }
        let Some(part) = self.region.part_of(to.address) else {
            return false;
        };
        let (jump, stub) = from.sites[site];
        let link = Link::new(
            to.address,
            from.address + u64::from(jump),
            from.address + u64::from(stub),
            from.generation,
        );
        if let (Some(links), Some(pool)) = (&self.shared, self.region.pool()) {
            let linked = links.link(pool, link, to);
            self.stats.links += u64::from(linked == Some(true));
            return linked.is_some();
        }
        if Self::leads(&self.region, &link) {
            return true;
        }
        self.links[part].push(link);
        Self::point(&mut self.region, link.jump, to.address);
        self.stats.links += 1;
        true
    }

    /// Whether `link` is a link now: the code of its jump is in the region,
    /// and the jump leads to its target.
    fn leads(region: &Region, link: &Link) -> bool {
        region.generation_of(link.jump) == Some(link.generation)
            && i64::from(region.displacement(link.jump + 1))
                == link.target.wrapping_sub(link.jump + 5) as i64
    }

    /// Set the jump of `link` back to its stub, when it is a link now.
    fn cut(region: &mut Region, stats: &mut Stats, link: &Link) {
        if Self::leads(region, link) {
            Self::point(region, link.jump, link.stub);
            stats.unlinks += 1;
        }
    }

    /// Write the displacement of the `jmp rel32` at `jump` so that it goes
    /// to `target`.
    fn point(region: &mut Region, jump: u64, target: u64) {
        region.patch(jump + 1, displacement(jump, target));
    }

    /// Forget the code of the part `part`, which the region dropped: a jump
    /// of the code that stays and that is linked into it goes back to its
    /// stub, and the jump cache is emptied. A jump inside the part is no code
    /// any more, and `cut` leaves it alone.
    fn drop_code(&mut self, part: usize) {
        for links in [&mut self.links[part], &mut self.retired[part]] {
            links.take_all(|link| Self::cut(&mut self.region, &mut self.stats, link));
        }
        self.clear_jumps();
    }

    /// Set every jump that was linked to the code at `address` back to its
    /// stub, and drop the entries of the jump cache that name it: its
    /// block is gone or holds other code now.
    pub fn unlink_to(&mut self, address: u64) {
        self.cut_links(address);
        for entry in self.jump_entries() {
            if entry.get().code == address {
                entry.set(JumpEntry::EMPTY);
            }
        }
    }

    /// `unlink_to` for code that the jump cache does not name: no block was
    /// filled into it for that code since it was emptied last.
    pub fn drop_links(&mut self, address: u64) {
        debug_assert!(
            self.jump_targets().all(|code| code != address),
            "the jump cache names the code at {address:#x}"
        );
        self.cut_links(address);
    }

    fn cut_links(&mut self, address: u64) {
        let Some(part) = self.region.part_of(address) else {
            return;
        };
        for links in [&mut self.links[part], &mut self.retired[part]] {
            links.take(address, |link| {
                Self::cut(&mut self.region, &mut self.stats, link);
            });
        }
    }

    /// Set every linked jump back to its stub and empty the jump cache: the
    /// code of the memory changed, or every block is dropped.
    pub fn unlink_all(&mut self) {
        // The logs keep their memory for the links that follow (card
        // #1282): a boot unlinks at every epoch.
        for links in self.links.iter_mut().chain(&mut self.retired) {
            links.take_all(|link| Self::cut(&mut self.region, &mut self.stats, link));
        }
        self.retired_part = self.retired.len();
        self.clear_jumps();
    }

    /// Empty the jump cache now, and leave every link of now to
    /// `unlink_some`: the owner starts to drop blocks, and wants to see which
    /// of the others still run. Until it is cut a link leads to its block as
    /// before, so the owner keeps each block whole until it dropped the links
    /// to it (`drop_links`). When links of the call before are left, those
    /// are cut first, and the links of now stay. The work does not grow with
    /// the count of links (card #2967: cutting them all took up to 39 ms).
    pub fn retire_links(&mut self) {
        self.clear_jumps();
        if self.retired.iter().all(LinkSet::is_empty) {
            std::mem::swap(&mut self.links, &mut self.retired);
            self.retired_part = 0;
        }
    }

    /// Cut at most `most` of the links that `retire_links` left.
    pub fn unlink_some(&mut self, most: usize) {
        let mut left = most;
        while left > 0
            && let Some(links) = self.retired.get_mut(self.retired_part)
        {
            left -= links.take_some(left, |link| {
                Self::cut(&mut self.region, &mut self.stats, link);
            });
            if links.is_empty() {
                self.retired_part += 1;
            }
        }
    }

    /// The code that each linked jump leads to, for the tests of an owner.
    pub fn link_targets(&self) -> impl Iterator<Item = u64> {
        self.links
            .iter()
            .chain(&self.retired)
            .flat_map(LinkSet::entries)
            .filter(|link| Self::leads(&self.region, link))
            .map(|link| link.target)
    }

    /// Every place of the jump cache.
    fn jump_entries(&self) -> impl Iterator<Item = &Cell<JumpEntry>> {
        self.jump.iter().flat_map(|set| &set.0)
    }

    /// The code that each entry of the jump cache names which can hit, in
    /// any address space, or that `take_back` can give, for the tests of an
    /// owner.
    pub fn jump_targets(&self) -> impl Iterator<Item = u64> {
        self.jump_entries()
            .map(Cell::get)
            .filter(|entry| {
                entry.of_generation(self.jump_generation.get()) || self.names_code(entry)
            })
            .map(|entry| entry.code)
    }

    /// The count of jumps that are linked now.
    pub fn linked(&self) -> usize {
        self.link_targets().count()
    }

    /// Empty the jump cache: code that its entries name may be gone, or the
    /// translation of virtual addresses changed. A new generation, so that it
    /// costs no write of its entries: it runs at every write of a table base,
    /// twice for each system call of a kernel without hardware PAN.
    pub fn clear_jumps(&mut self) {
        self.clear_jumps_shared();
        self.stats.clears += 1;
    }

    /// `clear_jumps` while a run of compiled code holds the JIT, from its
    /// thunk (card T3-D2). The caller counts it (`count_shared`) and tags
    /// the context of the run (`tag_context`).
    #[inline]
    pub fn clear_jumps_shared(&self) {
        self.hide_jumps_shared();
        self.jump_code.set(self.jump_generation.get());
    }

    /// Empty the jump cache because the translation of virtual addresses
    /// changed, and nothing else: the code that its entries name holds as
    /// before. No entry hits after it, and `take_back` gives the code of one
    /// again when its PC still leads to the same physical address (macos-m1
    /// card #3866).
    pub fn hide_jumps(&mut self) {
        self.hide_jumps_shared();
        self.stats.clears += 1;
    }

    /// `hide_jumps` from the thunk of a run, as `clear_jumps_shared`.
    #[inline]
    pub fn hide_jumps_shared(&self) {
        let again = self.jump_generation.get() >= JUMP_GENERATION_LAST;
        let generation = if again {
            for entry in self.jump_entries() {
                entry.set(JumpEntry::EMPTY);
            }
            self.jump_code.set(JUMP_GENERATION_STEP);
            JUMP_GENERATION_STEP
        } else {
            self.jump_generation.get() + JUMP_GENERATION_STEP
        };
        self.jump_generation.set(generation);
        self.jump_filter.clear(generation, again);
    }

    /// Drop the entries of the jump cache whose virtual PC is in the 4 KiB
    /// page of `va`, of every address space and context: an invalidation
    /// of the owner named that page, and only that page (riscv64 3c card
    /// C3). The entries of a page sit in `PAGE_JUMPS` sets next to each
    /// other, so this looks at those and at no other.
    pub fn drop_jump_page(&mut self, va: u64) {
        debug_assert!(!self.spread, "the entries of a page have many places");
        let page = va & !0xfff;
        let first = jump_index(page, 0);
        let mut dropped = 0;
        for at in 0..PAGE_JUMPS {
            for entry in &self.jump[(first + at) & (JUMP_SETS - 1)].0 {
                let pc = entry.get().pc;
                if pc != JumpEntry::EMPTY.pc && pc & !0xfff == page {
                    self.jump_filter.forget(&entry.replace(JumpEntry::EMPTY));
                    dropped += 1;
                }
            }
        }
        self.stats.page_drops += 1;
        self.stats.page_dropped += dropped;
    }

    /// Drop the entries of the jump cache that were fetched through a mapping
    /// that holds one of the `count` pages of 4 KiB from the page number
    /// `page`, of every address space and context (card #2990). A number
    /// counts from the address bit 12, and only its low 44 bits are read. A
    /// run of compiled code may hold the JIT, from its thunk.
    pub fn drop_jump_pages(&self, page: u64, count: u64) {
        let page = page & JUMP_PAGES;
        let gone = |entry: &JumpEntry| {
            let (number, within) = entry.mapping();
            let first = number << within;
            // The mapping starts inside the pages, or they start inside it.
            first.wrapping_sub(page) & JUMP_PAGES < count
                || page.wrapping_sub(first) & JUMP_PAGES < 1 << within
        };
        let mut drops = self.jump_drops.get();
        drops.asked += 1;
        let mut parts = self.jump_filter.parts(page, count);
        drops.looks += u64::from(parts != 0);
        let generation = self.jump_generation.get();
        while parts != 0 {
            let first = parts.trailing_zeros() as usize * PART;
            parts &= parts - 1;
            for place in self.jump[first..first + PART].iter().flat_map(|set| &set.0) {
                let entry = place.get();
                if entry.of_generation(generation) && gone(&entry) {
                    self.jump_filter.forget(&entry);
                    place.set(JumpEntry {
                        key: entry.key | JUMP_DROPPED,
                        ..entry
                    });
                    drops.dropped += 1;
                }
            }
        }
        self.jump_drops.set(drops);
    }

    /// Drop the entries of the jump cache that were filled in the address
    /// space `space` (`set_jump_space`). A run of compiled code may hold the
    /// JIT, from its thunk, which then tags its context (`tag_context`).
    pub fn drop_jump_space(&self, space: u64) {
        self.jump_spaces.forget(space);
        if space == self.jump_spaces.now.get() {
            self.enter_jump_space(space);
        }
        let mut drops = self.jump_drops.get();
        drops.spaces += 1;
        self.jump_drops.set(drops);
    }

    /// Fill and hit in the space `space` from now on. When the numbers are
    /// used up the cache is emptied, and they start again.
    fn enter_jump_space(&self, space: u64) {
        let number = self.jump_spaces.number(space).unwrap_or_else(|| {
            self.hide_jumps_shared();
            self.jump_spaces.restart();
            self.jump_spaces.number(space).expect("a number is free")
        });
        self.jump_spaces.now.set(space);
        self.jump_space.set(u64::from(number) << JUMP_SPACE_SHIFT);
        if self.spread {
            self.jump_salt.set(jump_salt(number));
        }
    }

    /// The parts of the jump cache dropped since the JIT was made.
    pub fn jump_drops(&self) -> JumpDrops {
        self.jump_drops.get()
    }

    /// Count the clears and the changes of the address space that a run
    /// made from its thunk (`clear_jumps_shared`, `set_jump_space_shared`).
    pub fn count_shared(&mut self, clears: u64, spaces: u64) {
        self.stats.clears += clears;
        self.stats.spaces += spaces;
    }

    /// The address space of the jump cache from now on (card J10): an
    /// entry hits only in the space that it was filled in. The owner names
    /// the ASID here and keeps the cache across a change of the tables that
    /// comes with a new ASID, as its TLB keeps its entries, instead of
    /// emptying it. The owner says what else a space stands for: entries that
    /// hold in no address space but one, or under no rights but those of now,
    /// have a name of their own. The context of a run takes the space of when
    /// it was made (`context`).
    #[inline]
    pub fn set_jump_space(&mut self, space: u64) {
        if self.set_jump_space_shared(space) {
            self.stats.spaces += 1;
        }
    }

    /// `set_jump_space` while a run of compiled code holds the JIT, from
    /// its thunk (card T3-D2). `true`: the space changed, and the caller
    /// counts it (`count_shared`) and tags the context (`tag_context`).
    #[inline]
    pub fn set_jump_space_shared(&self, space: u64) -> bool {
        if space != self.jump_spaces.now.get() {
            self.enter_jump_space(space);
            true
        } else {
            false
        }
    }

    /// The generation and the space that a key of an entry holds now:
    /// `Context::jump_generation` of a run made now.
    #[inline]
    pub fn jump_tag(&self) -> u64 {
        self.jump_generation.get() + self.jump_space.get()
    }

    /// Put the code `to` into the jump cache for the virtual PC `pc` in the
    /// context of `key` (H6). The caller checked that `to` holds the block
    /// of `pc` in that context now. `span`: log2 of the size of the mapping
    /// that `pc` is fetched through, or `SPAN_UNKNOWN`.
    pub fn fill(&mut self, pc: u64, key: u64, span: u8, to: &Entry) {
        if self.fill_shared(pc, key, span, to) {
            self.stats.fills += 1;
        }
    }

    /// `fill` while a run of compiled code holds the JIT, from its thunk
    /// (`JUMP`). `false`: nothing was filled. The caller counts it.
    #[inline]
    pub fn fill_shared(&self, pc: u64, key: u64, span: u8, to: &Entry) -> bool {
        if key == 0 || !self.current(to) {
            return false;
        }
        self.fill_code(pc, key, span, 0, to.address);
        true
    }

    /// `fill_shared` for the code at `code`, which the caller knows to be
    /// current. `key` is not 0. `phys`: the physical address that `pc` is
    /// fetched from, for `take_back`, or 0.
    #[inline]
    pub fn fill_code(&self, pc: u64, key: u64, span: u8, phys: u64, code: u64) {
        let entry = JumpEntry::new(pc, key + self.jump_tag(), span, phys, code);
        let index = jump_index(pc, self.jump_salt.get());
        let [first, second] = &self.jump[index].0;
        let before = first.replace(entry);
        // The entry that was used last moves on, and the other one goes. One
        // that cannot hit leaves the place alone.
        let gone = if before.of_generation(self.jump_generation.get()) {
            second.replace(before)
        } else {
            before
        };
        self.jump_filter.forget(&gone);
        self.jump_filter.note(index, &entry);
    }

    /// The code that `entry` names holds: nothing that ends code happened
    /// since it was filled (`clear_jumps`), and it says where its PC was
    /// fetched from.
    #[inline]
    fn names_code(&self, entry: &JumpEntry) -> bool {
        entry.phys() != 0 && entry.key & JUMP_GENERATIONS >= self.jump_code.get()
    }

    /// A miss of the jump cache for `pc` in the context of `key`, which the
    /// owner just translated to the physical address `phys`, through a mapping
    /// of the span `span` (`fill_code`), and may execute: the code of the
    /// entry of this PC in its set, when it was filled for the same address. It was hidden (`hide_jumps`), or an
    /// invalidation named its page or its address space. It hits again from
    /// now on. This reads the line of the host's cache that the miss just
    /// read, where the tables behind the jump cache are cold (macos-m1 card
    /// #3866).
    #[inline]
    pub fn take_back(&self, pc: u64, key: u64, span: u8, phys: u64) -> Option<u64> {
        let index = jump_index(pc, self.jump_salt.get());
        for place in &self.jump[index].0 {
            let entry = place.get();
            let same = entry.pc == pc
                && entry.key as u32 == key as u32
                && entry.phys() == phys
                && self.names_code(&entry);
            if same {
                let back = JumpEntry::new(pc, key + self.jump_tag(), span, phys, entry.code);
                // It hits as it is: the thunk that ran the last instruction of a
                // block comes here without a look.
                if entry == back {
                    return Some(entry.code);
                }
                place.set(back);
                self.jump_filter.forget(&entry);
                self.jump_filter.note(index, &back);
                return Some(entry.code);
            }
        }
        None
    }

    /// The code that the jump cache gives for `pc` in the context of `key`.
    #[inline]
    pub fn jump_target(&self, pc: u64, key: u64) -> Option<u64> {
        let set = &self.jump[jump_index(pc, self.jump_salt.get())].0;
        let key = key.wrapping_add(self.jump_tag());
        let mut entries = set.iter().map(Cell::get);
        entries
            .find(|entry| entry.pc == pc && entry.key == key)
            .map(|entry| entry.code)
    }

    /// Put `defect` into every block compiled from now on. For the tests
    /// of K2 and K3 only (3e DESIGN.md J2): a guest never runs with one.
    pub fn seed_defect(&mut self, defect: Defect) {
        self.defect = defect;
    }

    /// Name every block compiled from now on in the perf map of the
    /// process (H13e), with the trampoline first.
    pub fn set_perf_map(&mut self, on: bool) -> std::io::Result<()> {
        if on && !self.perf_map {
            let (address, bytes) = self.trampoline;
            perf::name(address, bytes, "vmlab-hv-jit enter")?;
        }
        self.perf_map = on;
        Ok(())
    }

    /// Whether blocks are named in the perf map: the caller names each
    /// block that it compiles with `name`.
    pub fn perf_map(&self) -> bool {
        self.perf_map
    }

    /// Name the code of `entry` in the perf map, when it is on. A failed
    /// write turns the map off, and says why.
    pub fn name(&mut self, entry: &Entry, label: &str) -> std::io::Result<()> {
        if !self.perf_map {
            return Ok(());
        }
        let written = perf::name(entry.address, u64::from(entry.bytes), label);
        if written.is_err() {
            self.perf_map = false;
        }
        written
    }

    /// Whether the code of `entry` is still in the region.
    #[inline]
    pub fn current(&self, entry: &Entry) -> bool {
        self.region.generation_of(entry.address) == Some(entry.generation)
    }

    /// Compile `shape`. A full region drops the code of its part written
    /// longest ago (H13c): every entry of that part is then of an older
    /// generation.
    pub fn compile(&mut self, shape: &Shape) -> Result<Entry, Refused> {
        let started = std::time::Instant::now();
        let result = self.compile_inner(shape);
        self.stats.compile_ns += started.elapsed().as_nanos() as u64;
        match &result {
            Ok(entry) => {
                self.stats.compiled += 1;
                self.stats.bytes += u64::from(entry.bytes);
            }
            // The block is compiled again when the region has room.
            Err(_) if self.full => {}
            Err(_) => self.stats.refused += 1,
        }
        result
    }

    fn compile_inner(&mut self, shape: &Shape) -> Result<Entry, Refused> {
        // The buffers of the emitter go back to the JIT also when it
        // refuses the block.
        let mut scratch = std::mem::take(&mut self.scratch);
        let result = self.place(shape, &mut scratch);
        self.scratch = scratch;
        result
    }

    /// Emit `shape` with the buffers of `scratch` and put its code into the
    /// region.
    fn place(&mut self, shape: &Shape, scratch: &mut emit::Scratch) -> Result<Entry, Refused> {
        let (fused, lazy) = emit::emit(
            shape,
            self.common,
            self.features,
            self.defect,
            self.host_flags,
            self.align_jumps,
            self.counting,
            scratch,
        )?;
        let asm = &scratch.asm;
        let labels = &scratch.sites;
        let mut sites = [(0, 0); SITES];
        for (n, (jump, stub)) in labels.iter().enumerate() {
            let position = |label| {
                asm.position(label)
                    .and_then(|at| u32::try_from(at).ok())
                    .ok_or(Refused::Size)
            };
            sites[n] = (position(*jump)?, position(*stub)?);
        }
        let len = asm.len();
        let base = match self.region.next(len) {
            Some(base) => base,
            None if self.region.is_shared() => {
                if !self.region.holds(len) {
                    return Err(Refused::Size);
                }
                // The first part is smaller by the trampoline.
                loop {
                    if !self.region.take() {
                        self.full = true;
                        return Err(Refused::Size);
                    }
                    if let Some(base) = self.region.next(len) {
                        break base;
                    }
                }
            }
            None => {
                // H13c: the code of the next part goes.
                if let Some(part) = self.region.advance() {
                    self.drop_code(part);
                    self.stats.resets += 1;
                }
                self.region.next(len).ok_or(Refused::Size)?
            }
        };
        asm.finish_into(base, &mut scratch.code)
            .ok_or(Refused::Size)?;
        let code = &scratch.code;
        self.region.put(base, code);
        if self.region.reused() {
            serialize();
        }
        for (jump, _) in &sites[..labels.len()] {
            debug_assert_eq!(code[*jump as usize], 0xe9, "a `jmp rel32`");
            let displacement = base + u64::from(*jump) + 1;
            self.stats.crossing += u64::from(!asm::inside_eight(displacement));
        }
        self.stats.linkable += labels.len() as u64;
        self.stats.padding += scratch.asm.padding() as u64;
        self.stats.guest += u64::from(shape.instructions);
        for (sum, bytes) in self.stats.hot.iter_mut().zip(scratch.hot) {
            *sum += u64::from(bytes);
        }
        self.stats.fused += fused;
        self.stats.lazy += lazy;
        Ok(Entry {
            address: base,
            generation: self.region.generation(),
            bytes: u32::try_from(code.len()).map_err(|_| Refused::Size)?,
            sites,
            site_count: labels.len() as u8,
        })
    }

    /// Run the block of `entry`, and the blocks that it chains to.
    ///
    /// # Safety
    /// `entry` is current (`current`), or was when the CPU last looked and the
    /// owner of the shared region keeps its part for it. `slots` and `frame` are the register
    /// slots and the frame of the block that `entry` was compiled from, as
    /// many as its shape names, and nothing else reads or writes them while
    /// it runs but the thunk of `context`, which `context.env` serves. The
    /// same holds for every block that a linked jump or the jump cache
    /// reaches from it: the frame and the tag of its `Chain` are alive.
    #[inline]
    pub unsafe fn enter(
        &self,
        entry: &Entry,
        context: *mut Context,
        slots: *mut u128,
        frame: *mut u64,
    ) -> u64 {
        // Another CPU can drop a part of a shared region at any moment. The
        // code stays until this CPU left it.
        debug_assert!(self.region.is_shared() || self.current(entry));
        // SAFETY: the caller's promise, and the trampoline keeps every
        // register that the ABI asks it to keep.
        unsafe { (self.enter)(context, entry.address, slots, frame) }
    }
}

#[cfg(test)]
mod tests;
