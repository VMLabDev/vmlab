//! The JIT forms of the riscv64 core (DESIGN.md G8): the blocks of the
//! loop compiled by the emitter of `vmlab-hv-tcg-jit`, which knows no guest.
//!
//! - G8a. A block is lowered into the block form once (`lower`), and its
//!   shape here: the inputs and the outputs of its last exit, the words of
//!   every other exit (a leave of the emitter), and its next PC. A block
//!   that ends at an instruction that the loop runs (`Stop`) moves the PC
//!   by a fixed distance and leaves. The PC at the entry is an input of
//!   the block (phase 3c H3a), so its code serves every virtual address of
//!   its physical code, and a leave finds the PC of its exit from the
//!   slot of the PC, which holds the entry of the block that left. A guard that fails and an access that faults leave
//!   through the thunk, and the loop writes the registers of that exit
//!   back from the frame of the block, as the interpreter does. The key of
//!   the context of a block (`context_key`) holds the mode, the translation
//!   mode of `satp` and whether `time` may be read; the ASID of `satp` is
//!   the address space of the jump cache.
//! - G8b. The loads and stores of 1 to 8 bytes are inline over the fast TLB
//!   of the JIT where the memory hands out host pages. An entry is filled
//!   after the thunk made the access through the TLB of `mmu` with PMP, for
//!   a page that PMP gives one answer, with the size of its mapping and
//!   whether it is global. What goes when (phase 3c card C3, DESIGN.md
//!   H2): the fast TLB keeps both levels (U, and S or M) and a set of
//!   tables for each of the last ASIDs (`FastTlb::switch`). A change of
//!   level drops nothing; a level is dropped when its own key changes (S
//!   and M, MXR); clearing SUM drops the pages of U-mode that S-mode filled
//!   under it. `sfence.vma` drops what `Mmu::take_fences` names: a page in
//!   every set, the entries of one ASID that are not global, or everything,
//!   as do a flush and a PMP write. A new ASID switches the set, a new root
//!   under the same ASID drops the entries of the set that are not global,
//!   and a change between Bare and a translation drops everything.
//! - G8c. A branch to a constant target in its page is a jump that the
//!   loop links (`run::Links`), and every other exit looks its target up in
//!   the jump cache, whose miss the thunk serves from the block store
//!   (`serve`, `run::serve`). A block that ends at `fence.i` goes to no
//!   block itself. `sfence.vma` of a page drops the entries of the jump
//!   cache of that page (`Jit::drop_jump_page`), unless a fetch went
//!   through a larger mapping that holds it (`Mmu::code_mapping_holds`):
//!   then, and for one of an ASID or of everything, the jump cache is
//!   emptied. A served miss takes a block whose stamp it saw hold under the
//!   same code mark without looking at the stamp again (H2d).
//! - G8d. The helpers of a block (the FP operations and `time`) are direct
//!   calls of compiled code (`pure_call`). Since phase 3c C2 (H1) so are
//!   the AMOs, `lr` and `sc` and the CSR reads of `lift::csr_in_block`
//!   (`effect_call`, the function the interpreter runs too), an access
//!   that an instruction of A had refused leaving the block through the
//!   exit of that instruction; the store-before-load `fence` is an
//!   `mfence` inline (`jit::Effect::fence`).
//! - G8e. No flag maps: a compare-and-branch of riscv64 is the select of the
//!   next PC that the emitter compiles as host flags.
//! - G8f. The code mark (`code_mark`): a write that ends translated code
//!   (`Memory::code_ends`, `Memory::ended_code`, or any write for a memory
//!   without watch words) kicks the run, and the next run unlinks every
//!   block and empties the jump cache before it goes on. The stamps of the
//!   block store decide, as for the interpreter, which block holds the code
//!   of now.
//!
//! The guest-free parts of the loop of compiled code are those of aarch64,
//! in `vmlab_hv_tcg::run` (DESIGN.md G8f, R1, card C8b): the entry into
//! compiled code and what it left (`run::enter`), the link that an exit
//! leaves for the next block (`run::Links`), a miss of the jump cache served
//! from the block store (`run::Store`, `run::serve`) and the runs that the
//! replay check compares (`run::check_due`). What stays here knows riscv64:
//! the shape of a block, the thunk, the fast TLB and when each cache goes.
//!
//! Sources read: none beyond the design and the documentation of
//! `vmlab-hv-tcg-jit`. No code of another JIT was read.

use super::check::{self, CHECK_RUNS, Event, Logged};
use super::{
    BLOCK_LIMIT, Callee, Cpu, LoweredNext, Outcome, Translated, access, access_bytes, is_load, mmu,
};
use crate::csr::{self, mstatus};
use crate::pmp::Kind;
use crate::state::{PC_SLOT, Privilege, SLOTS, State};
use std::ffi::c_void;
use vmlab_hv_tcg::Memory;
use vmlab_hv_tcg::run::{self, Exit};
use vmlab_hv_tcg_ir::block::{self, Code, FIRST_EFFECT, Op, Place, Slot};
use vmlab_hv_tcg_jit as jit;

/// The slots of compiled code: those of `state::REGISTER_FILE`, the last
/// of them the PC (`state::PC_SLOT`), which a block reads at its entry and
/// whose next value the emitter writes (`jit::Next`).
const JIT_SLOTS: usize = PC_SLOT + 1;
/// Every slot holds one word (`jit::Shape::narrow`).
const NARROW: u128 = (1 << JIT_SLOTS) - 1;
/// What the thunk returns to leave a block through its exit `n`: `LEAVE + n`.
const LEAVE: u64 = 0x100;
/// What the thunk returns for a request that it does not know.
const HOST_ERROR: u64 = 0xff;
/// The most instructions of one run of compiled code. A line that a device
/// raises from another thread is looked at between two runs, so this
/// bounds the time until its interrupt is taken. A store that changes the
/// lines, or that ends translated code, ends the run at once.
const CHUNK: u64 = 1 << 14;

/// The key of a block, as `Cpu::blocks` holds it: its physical PC, its
/// limit and the key of its context (phase 3c H3b). The jump cache keeps
/// the virtual PC, in the address space of the ASID.
pub(super) type BlockKey = (u64, u32, u32);

/// Whether `VMLAB_HV_JIT` leaves the JIT forms on, their default.
pub(super) fn on_from_environment() -> bool {
    !matches!(
        std::env::var("VMLAB_HV_JIT").as_deref(),
        Ok("0" | "off" | "false")
    )
}

/// The key of the context of a block (G8a): never 0, below 2^32. Bit 0 is
/// set, bits 1 and 2 hold the mode, bits 3 to 6 the mode of `satp`, and bit
/// 7 whether the mode may read `time` (the read is then a helper call in
/// the block, G7c). SUM, MXR and MPRV are not in it: compiled code takes
/// them where it makes an access, from the state (the thunk) or from a fast
/// TLB that is dropped when they change. FS is not in it: the lifted code
/// reads it from `mstatus` (R7). The ASID is the address space of the jump
/// cache, so that the blocks of a kernel serve every process.
pub(super) fn context_key(state: &State) -> u32 {
    let mode = (state.csr.satp >> 60) as u32 & 0xf;
    let time = csr::counter_enabled(state, 1, state.privilege);
    1 | (state.privilege as u32) << 1 | mode << 3 | u32::from(time) << 7
}

/// Whether a block of the context `key` reads `time` with a helper call.
pub(super) fn context_reads_time(key: u32) -> bool {
    key >> 7 & 1 == 1
}

/// The counts of the JIT forms of one hart.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct JitCounts {
    /// Blocks compiled, and refused by the emitter (they run in the
    /// interpreter).
    pub compiled: u64,
    pub refused: u64,
    /// Runs of compiled code.
    pub runs: u64,
    /// Exits through a linked jump or a stub, and hits of the jump cache:
    /// 0 unless the code counts (`Cpu::set_jit_counting`), as `inline`.
    pub chained: u64,
    pub hits: u64,
    /// Misses of the jump cache that the thunk served.
    pub served: u64,
    /// Jumps linked.
    pub links: u64,
    /// Links that were cut.
    pub unlinks: u64,
    /// Exits through a guard that failed or an access that faulted.
    pub leaves: u64,
    /// Loads and stores inline over the fast TLB, those that missed it,
    /// and its fills.
    pub inline: u64,
    pub misses: u64,
    pub fills: u64,
    /// Runs that a write into translated code or a change of the lines
    /// ended at the next block head.
    pub kicks: u64,
    /// New code marks: every link and the jump cache dropped.
    pub epochs: u64,
    /// Runs that the replay check compared with the interpreter (O2).
    pub checked: u64,
    /// Drops of the fast TLB by cause (phase 3c C1 and C3, DESIGN.md K3,
    /// H2): of one level, for a change of its key (S and M, MXR); of
    /// everything for a flush, a PMP write or `sfence.vma` of everything;
    /// for a change of `satp` (everything between Bare and a translation,
    /// the entries that are not global for a new root under the same ASID);
    /// of everything for a change of the host mapping or of the kind of
    /// memory access; of one page for `sfence.vma` of an address; of one
    /// ASID for `sfence.vma` of an ASID; and of the pages of U-mode that
    /// S-mode filled under SUM, when SUM is cleared.
    pub drops_level: u64,
    pub drops_epoch: u64,
    pub drops_satp: u64,
    pub drops_memory: u64,
    pub drops_page: u64,
    pub drops_space: u64,
    pub drops_sum: u64,
    /// Changes of the set of the fast TLB for a new ASID.
    pub switches: u64,
    /// The jump cache emptied for `sfence.vma`, a flush or `satp`, and the
    /// drops of its entries of one page.
    pub jump_clears: u64,
    pub jump_pages: u64,
    /// The bytes of code in the region, and the drops of its oldest part.
    pub bytes: u64,
    pub resets: u64,
}

/// The fast TLB entries of a level are valid for the data accesses of one
/// privilege under one MXR (G8b). `satp` is the set of tables, and SUM is
/// followed apart (`Forms::sum_pages`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FastKey {
    privilege: u8,
    mxr: bool,
}

/// The most pages of U-mode filled at the upper level under SUM that
/// `Forms::sum_pages` names. Past that, clearing SUM drops the level.
const SUM_PAGES: usize = 64;

/// `satp` before the first run: no mode, so the first run takes the set of
/// its ASID.
const NO_SATP: u64 = u64::MAX;

/// The JIT of one hart and what its runs keep.
pub(super) struct Forms {
    jit: jit::Jit,
    slots: Box<[u128; JIT_SLOTS]>,
    fast: Box<jit::tlb::FastTlb>,
    fast_keys: [Option<FastKey>; 2],
    /// The pages of U-mode that S-mode filled into the upper level while
    /// SUM was set, since SUM was last clear: they go when it is cleared.
    /// `None`: more than `SUM_PAGES`, and the whole level goes.
    sum_pages: Option<Vec<u64>>,
    /// `Mmu::epoch`, `satp`, the host mapping and the code mark at the
    /// last run.
    mmu_epoch: u64,
    satp: u64,
    mapping: Option<(u64, u64)>,
    mark: u64,
    /// The memory has watch words: the blocks' pages are watched, and
    /// `Memory::ended_code` counts the writes that ended code.
    watched: bool,
    /// The link that the last run left for the next block, under the code
    /// mark and `Mmu::epoch` of its exit.
    links: run::Links,
    counts: JitCounts,
    /// The lists that a compile hands to the emitter (phase 3c C6).
    shape: ShapeBuffers,
}

/// The lists of a block that the emitter reads (`jit::Shape`), kept by the
/// hart from one compile to the next (phase 3c C6, DESIGN.md H5a, as 3e
/// DESIGN.md J11 for aarch64): once they have grown to the size of the
/// blocks, a compile makes no heap call for them.
#[derive(Default)]
struct ShapeBuffers {
    inputs: Vec<(Place, u32)>,
    outputs: Vec<(u32, Place)>,
    leaves: Vec<Vec<Slot>>,
    calls: Vec<jit::Effect>,
}

/// The first `len` lists of `lists`, empty, with the memory that they had.
fn refill<T>(lists: &mut Vec<Vec<T>>, len: usize) -> &mut [Vec<T>] {
    if lists.len() < len {
        lists.resize_with(len, Vec::new);
    }
    let lists = &mut lists[..len];
    for list in lists.iter_mut() {
        list.clear();
    }
    lists
}

/// The first `len` effects of `effects`, empty, with the memory that their
/// lists had.
fn refill_effects(effects: &mut Vec<jit::Effect>, len: usize) -> &mut [jit::Effect] {
    if effects.len() < len {
        effects.resize_with(len, jit::Effect::default);
    }
    let effects = &mut effects[..len];
    for effect in effects.iter_mut() {
        let mut reads = std::mem::take(&mut effect.reads);
        let mut writes = std::mem::take(&mut effect.writes);
        reads.clear();
        writes.clear();
        *effect = jit::Effect {
            reads,
            writes,
            ..jit::Effect::default()
        };
    }
    effects
}

/// The bytes of a compiled form, which the store counts with its block.
pub(super) const COMPILED_BYTES: usize = std::mem::size_of::<Compiled>();

/// The compiled form of one block of the store.
#[derive(Debug)]
pub(super) struct Compiled {
    /// The block that it is the form of, in the store (a `Box`).
    owner: *const Translated,
    /// The frame of the block (`Translated::frame`), which compiled code
    /// works in, and its words (phase 3c H4b): the block and its compiled
    /// form share one frame and one list of operations, compiled code
    /// rewriting neither. The interpreter runs on a copy of the frame
    /// (`interpret`), and every word that an operation reads is either a
    /// constant, which nothing writes, or written before it is read.
    frame: *mut u64,
    words: usize,
    entry: Option<jit::Entry>,
    /// The instructions that its head takes from the budget: those of its
    /// last exit.
    instructions: u32,
    /// Its runs that the replay check compared (O2).
    checks: u32,
}

// SAFETY: `owner` points at the block of the store that holds this form
// (`Translated::compiled`), inside the same `Cpu`: the two move between
// threads together, and only that `Cpu`, from the thread that runs it,
// reads through the pointer. The vCPU of a machine moves its hart to its
// own thread (card C6).
unsafe impl Send for Compiled {}

impl Compiled {
    /// The form of a block that the JIT does not take: no code, so that it
    /// is not tried again.
    fn none(owner: *const Translated) -> Self {
        Self {
            owner,
            frame: std::ptr::NonNull::dangling().as_ptr(),
            words: 0,
            entry: None,
            instructions: 0,
            checks: 0,
        }
    }

    /// The frame that its code works in.
    fn frame_mut(&mut self) -> &mut [u64] {
        // SAFETY: `frame` is the buffer of the frame of the block that owns
        // this form, which lives as long as the form and is never resized
        // after its translation; only the thread of the hart touches it.
        unsafe { std::slice::from_raw_parts_mut(self.frame, self.words) }
    }

    /// The operations of its block.
    fn ops(&self) -> &[Op] {
        // SAFETY: the block owns this form and outlives it.
        unsafe { &(*self.owner).ops }
    }
}

impl run::Block for Compiled {
    fn code(&self) -> Option<jit::Entry> {
        self.entry
    }

    fn checks(&mut self) -> &mut u32 {
        &mut self.checks
    }
}

/// The block store as a miss of the jump cache looks in it: the block of
/// the key whose stamp holds for the memory now, with its compiled form.
/// `mark` is the code mark of the run, and the memory's now (`serve`).
struct Current<'a, M> {
    blocks: &'a super::Blocks,
    memory: &'a M,
    mark: (u64, bool),
}

impl<M: Memory> run::Store for Current<'_, M> {
    type Key = BlockKey;
    type Block = Compiled;

    fn current(&self, key: &BlockKey) -> Option<&Compiled> {
        let block = self.blocks.get(key)?;
        // Under the code mark at which its stamp last held, no write ended
        // code since (H2d): only a block that is watched is compiled, and a
        // write into its page moves the mark.
        if block.checked.get() != Some(self.mark) {
            if block.stamp.is_none()
                || block.stamp != self.memory.code_stamp(block.start, block.len as usize)
            {
                return None;
            }
            block.checked.set(Some(self.mark));
        }
        let compiled = block.compiled.as_deref()?;
        if compiled.entry.is_some() {
            block.runs.set(block.runs.get().saturating_add(1));
        }
        Some(compiled)
    }
}

/// A hart with the JIT forms can move to the thread of its vCPU.
const _: () = {
    const fn send<T: Send>() {}
    send::<Cpu<vmlab_hv_tcg::FlatMemory>>();
};

/// The links that one insert into the store cuts after a turn. A block has
/// two or three, so they are gone long before the next turn.
const UNLINKS: usize = 64;

impl Forms {
    fn new<M: Memory>(memory: &M) -> std::io::Result<Self> {
        let mut jit = jit::Jit::new()?;
        jit.set_memory(memory_kind(memory));
        Ok(Self {
            jit,
            slots: Box::new([0; JIT_SLOTS]),
            fast: jit::tlb::FastTlb::new(),
            fast_keys: [None; 2],
            sum_pages: Some(Vec::new()),
            mmu_epoch: 0,
            satp: NO_SATP,
            mapping: memory.host_mapping(),
            mark: 0,
            watched: false,
            links: run::Links::default(),
            counts: JitCounts::default(),
            shape: ShapeBuffers::default(),
        })
    }

    pub(super) fn counts(&self) -> JitCounts {
        let stats = self.jit.stats;
        JitCounts {
            refused: stats.refused,
            compiled: stats.compiled,
            links: stats.links,
            unlinks: stats.unlinks,
            fills: self.fast.fills,
            bytes: stats.bytes,
            resets: stats.resets,
            ..self.counts
        }
    }

    /// The blocks compiled from now on count (`Cpu::set_jit_counting`).
    pub(super) fn count(&mut self) {
        self.jit.counting = true;
    }

    /// Seed the defect of the tests (`Cpu::seed_jit_defect`).
    pub(super) fn seed_defect(&mut self, defect: jit::Defect) {
        self.jit.seed_defect(defect);
    }

    /// The store turned (phase 3c H4a): the blocks of its old generation
    /// leave from now on. No entry of the jump cache may lead to one, and
    /// the link that the last run left goes too. The links of now are cut a
    /// few at a time (`unlink_some`), and those to a block before it leaves
    /// (`drop_left`). The fast TLB keeps its entries: they name no block.
    pub(super) fn retire_blocks(&mut self) {
        self.jit.retire_links();
        self.links.forget();
    }

    /// A block went into the store: cut a few of the links that the last
    /// turn left.
    pub(super) fn unlink_some(&mut self) {
        self.jit.unlink_some(UNLINKS);
    }

    /// The block of `compiled` leaves the store after a turn, which emptied
    /// the jump cache: no link may lead to it.
    pub(super) fn drop_left(&mut self, compiled: &Compiled) {
        if let Some(entry) = compiled.entry {
            if self.jit.current(&entry) {
                self.jit.drop_links(entry.address);
            }
            self.links.forget_from(&entry);
        }
    }

    /// The links to the code of no block of `blocks`, and the entries of the
    /// jump cache for code that no lookup in it finds.
    pub(super) fn dangling(&self, blocks: &super::Blocks) -> usize {
        fn code<'a>(
            blocks: impl Iterator<Item = &'a Translated>,
        ) -> std::collections::HashSet<u64> {
            blocks
                .filter_map(|block| block.compiled.as_ref()?.entry)
                .map(|entry| entry.address)
                .collect()
        }
        let (held, found) = (code(blocks.values()), code(blocks.found()));
        let links = self.jit.link_targets().filter(|at| !held.contains(at));
        let jumps = self.jit.jump_targets().filter(|at| !found.contains(at));
        links.count() + jumps.count()
    }

    /// The store drops every block.
    pub(super) fn forget(&mut self) {
        self.jit.unlink_all();
        self.fast.flush();
        self.links.forget();
    }

    /// The store dropped the block of `compiled`.
    pub(super) fn drop_compiled(&mut self, compiled: &Compiled) {
        if let Some(entry) = compiled.entry {
            if self.jit.current(&entry) {
                self.jit.unlink_to(entry.address);
            }
            self.links.forget_from(&entry);
        }
    }

    /// A block was translated from the physical page of `address`, which
    /// the memory watches (H11a): a store into it goes through the thunk
    /// until an entry is filled again.
    pub(super) fn code_page(&mut self, address: u64) {
        self.watched = true;
        self.fast.drop_writes(address);
    }
}

/// How compiled code reaches the memory: inline where it hands out host
/// pages.
fn memory_kind<M: Memory>(memory: &M) -> jit::Memory {
    if memory.host_mapping().is_some() {
        jit::Memory::Inline
    } else {
        jit::Memory::Thunk
    }
}

/// The value whose change means that a write may have ended translated
/// code (G8f).
fn code_mark<M: Memory>(memory: &M, watched: bool) -> u64 {
    match memory.code_ends() {
        Some(ends) => ends,
        None if watched => memory.ended_code(),
        None => memory.generation(),
    }
}

/// The words of a place.
fn words(place: Place) -> impl Iterator<Item = Slot> {
    std::iter::once(place.slot).chain(place.wide.then_some(place.slot + 1))
}

/// Compile the block `owner` in the context `key`. Its code serves every
/// virtual address of its physical code: the next PC of a constant
/// distance, or a select of two (a branch), is relative to the PC of the
/// entry, which the emitter links to a target in the page (H5, phase 3c
/// H3c). `None`: a block that the JIT does not take (one that ends at its
/// first instruction). The compiled form shares the frame and the
/// operations of the block (H4b), and the lists that the emitter reads go
/// into `buffers` (phase 3c C6).
fn compile<M: Memory>(
    jit: &mut jit::Jit,
    buffers: &mut ShapeBuffers,
    owner: &mut Translated,
    key: u32,
) -> Option<Box<Compiled>> {
    let frame = owner.frame.as_mut_ptr();
    let frame_words = owner.frame.len();
    let owner: &Translated = owner;
    let last = &owner.exits[owner.last];
    if last.completed == 0 {
        return None;
    }
    let next = match &last.next {
        LoweredNext::Stop { distance, .. } => jit::NextPc::Fixed(*distance),
        LoweredNext::Relative(place) => jit::NextPc::Relative(*place),
        LoweredNext::Pc(place) => jit::NextPc::Absolute(*place),
    };
    Slot::try_from(frame_words).ok()?;
    let mut compiled = Box::new(Compiled {
        owner,
        frame,
        words: frame_words,
        entry: None,
        instructions: last.completed,
        checks: 0,
    });
    let ShapeBuffers {
        inputs,
        outputs,
        leaves,
        calls,
    } = buffers;
    inputs.clear();
    inputs.extend(
        owner
            .inputs
            .iter()
            .map(|(place, register)| (*place, u32::from(*register))),
    );
    outputs.clear();
    outputs.extend(
        owner
            .writes(last)
            .iter()
            .map(|(register, place)| (u32::from(*register), *place)),
    );
    let leaves = refill(leaves, owner.exits.len());
    for (exit, list) in owner.exits.iter().zip(leaves.iter_mut()) {
        list.extend(
            owner
                .writes(exit)
                .iter()
                .flat_map(|(_, place)| words(*place)),
        );
        if let LoweredNext::Pc(place) | LoweredNext::Relative(place) = &exit.next {
            list.extend(words(*place));
        }
    }
    let calls = refill_effects(calls, owner.calls.len());
    for (index, (call, effect)) in owner.calls.iter().zip(calls.iter_mut()).enumerate() {
        let (function, leave) = match call.callee {
            Callee::Pure(_) => (pure_call as jit::Thunk, None),
            Callee::Atomic { exit, .. } => (effect_call::<M> as jit::Thunk, Some(exit as u32)),
            Callee::Csr(_) => (effect_call::<M> as jit::Thunk, None),
            Callee::Fence => {
                effect.fence = true;
                continue;
            }
        };
        effect
            .reads
            .extend(call.args().iter().copied().flat_map(words));
        effect
            .writes
            .extend(call.result.into_iter().flat_map(words));
        effect.leave = leave;
        effect.direct = Some((function as usize as u64, index as u64));
    }
    let tag: *mut Compiled = &mut *compiled;
    let chain = jit::Chain {
        frame: frame as u64,
        tag: tag as u64,
        key: u64::from(key),
        side_key: u64::from(key),
        // The offset in the page of the entry, the same at every virtual
        // address that maps the physical code.
        page_offset: (owner.start & 0xfff) as u32,
        sites: !owner.fence,
        jumps: !owner.fence,
        verify: false,
        serve: !owner.fence,
        terminal: false,
    };
    let shape = jit::Shape {
        ops: &owner.ops,
        generics: &owner.generics,
        frame: &owner.frame,
        accesses: &[],
        calls,
        leaves,
        inputs,
        outputs,
        instructions: compiled.instructions,
        chain: Some(chain),
        next: Some(jit::Next {
            pc: PC_SLOT as u32,
            kind: next,
        }),
        memory: jit.memory(),
        sides: &[],
        narrow: NARROW,
        shared: None,
    };
    let entry = jit.compile(&shape).ok();
    compiled.entry = entry;
    Some(compiled)
}

/// What the thunk of a run reaches.
struct Env<M> {
    memory: *mut M,
    mmu: *mut mmu::Mmu,
    state: *const State,
    reservation: *mut Option<super::Reservation>,
    blocks: *const super::Blocks,
    jit: *const jit::Jit,
    fast: *mut jit::tlb::FastTlb,
    sum_pages: *mut Option<Vec<u64>>,
    slots: *const u128,
    lines: *const crate::trap::Lines,
    context: *mut jit::Context,
    key: u32,
    level: usize,
    inline: bool,
    watched: bool,
    mark: u64,
    pending_lines: u64,
    /// The log of the memory calls of a checked run (O2).
    log: Option<Vec<Event>>,
    /// The exception of the access that left the block.
    failed: Option<crate::trap::Trap>,
    served: u64,
    misses: u64,
    kicks: u64,
}

impl<M: Memory> Env<M> {
    /// End the run at the next block head when a write ended translated
    /// code or the lines changed.
    fn look(&mut self) {
        // SAFETY: the pointers of the run, which compiled code does not hold
        // while it calls the thunk.
        let (memory, lines) = unsafe { (&*self.memory, &*self.lines) };
        if code_mark(memory, self.watched) != self.mark || lines.pending() != self.pending_lines {
            // SAFETY: the context of the run.
            unsafe { jit::seat::kick(self.context) };
            self.kicks += 1;
        }
    }

    /// Fill the fast TLB for the access `op` that the thunk made (G8b).
    fn fill(&mut self, op: &Op, address: u64) {
        if !self.inline {
            return;
        }
        let bytes = access_bytes(op.code) as u64;
        let load = is_load(op.code);
        // SAFETY: as in `look`.
        let (memory, mmu, state, reservation, fast, sum_pages) = unsafe {
            (
                &mut *self.memory,
                &mut *self.mmu,
                &*self.state,
                &*self.reservation,
                &mut *self.fast,
                &mut *self.sum_pages,
            )
        };
        // A store of the hart keeps its reservation through the memory
        // (`own_write`), so no write entry serves it while it holds one.
        if (address & 0xfff) + bytes > 0x1000 || (!load && reservation.is_some()) {
            return;
        }
        let kind = if load { Kind::Load } else { Kind::Store };
        let privilege = mmu::data_privilege(state);
        let Ok(translated) = mmu.translate(memory, state, address, bytes, kind, privilege) else {
            return;
        };
        if !translated.page_uniform {
            return;
        }
        let Some(page) = memory.host_page(translated.address & !0xfff) else {
            return;
        };
        if !load && page.watch == 0 {
            return;
        }
        let watch = if load { 0 } else { page.watch };
        // S-mode reaches a page of U-mode only under SUM: the entry goes
        // when SUM is cleared.
        if privilege == Privilege::Supervisor
            && translated.user
            && let Some(pages) = sum_pages
        {
            if pages.len() < SUM_PAGES {
                pages.push(address & !0xfff);
            } else {
                *sum_pages = None;
            }
        }
        fast.fill(
            self.level,
            !load,
            address,
            page.base,
            watch,
            translated.address,
            translated.span,
            translated.global,
        );
    }
}

/// The thunk of compiled code: the operations that it has no inline form
/// for, the loads and stores that miss the fast TLB or that are not inline,
/// a guard that fails, a store into a watched page, and a miss of the jump
/// cache (`jit::JUMP`).
///
/// # Safety
/// `env` is the `Env<M>` of the run, `tag` the `Compiled` whose code runs,
/// and `index` one of its operations, which the emitter checked against its
/// frame.
unsafe extern "sysv64" fn thunk<M: Memory>(env: *mut c_void, index: u64, tag: *mut c_void) -> u64 {
    // SAFETY: the caller's promise.
    let env = unsafe { &mut *env.cast::<Env<M>>() };
    if index & !u64::from(u32::MAX) == jit::JUMP {
        // SAFETY: as above.
        return unsafe { serve(env) };
    }
    if index == jit::TERMINAL {
        return 0;
    }
    // SAFETY: the block lives in the store while its code runs.
    let compiled = unsafe { &mut *tag.cast::<Compiled>() };
    // SAFETY: as above.
    let owner = unsafe { &*compiled.owner };
    let request = index & !u64::from(u32::MAX);
    let op = compiled.ops()[(index & u64::from(u32::MAX)) as usize];
    let frame = compiled.frame_mut();
    match request {
        0 => {}
        jit::MISS => env.misses += 1,
        jit::WATCHED => {
            // An inline store into a page whose watch word it found odd
            // after its write: the stamps move, as `write` moves them.
            let address = frame[usize::from(op.a)];
            let bytes = access_bytes(op.code);
            // SAFETY: as in `Env::look`.
            let (memory, fast) = unsafe { (&mut *env.memory, &*env.fast) };
            if let Some(entry) = fast.lookup(env.level, true, address, bytes as u8) {
                memory.wrote_straight(entry.phys | (address & 0xfff), bytes);
            }
            env.look();
            return 0;
        }
        _ => return HOST_ERROR,
    }
    if (op.code as u8) < FIRST_EFFECT {
        // SAFETY: the lowering checked every operation against the frame and
        // the generic operations of the block; the words of the next PC are
        // in the frame too.
        return if unsafe { block::step_unchecked(&op, frame, &owner.generics) } {
            0
        } else {
            HOST_ERROR
        };
    }
    match op.code {
        Code::Guard => LEAVE + op.imm,
        // SAFETY: as above.
        Code::Call => unsafe { run_call(env, compiled, op.imm as usize) },
        _ => {
            let address = frame[usize::from(op.a)];
            // SAFETY: as in `Env::look`.
            let done = unsafe {
                match &mut env.log {
                    Some(log) => access(
                        &op,
                        frame,
                        &mut Logged {
                            memory: &mut *env.memory,
                            log,
                        },
                        &mut *env.mmu,
                        &mut *env.reservation,
                        &*env.state,
                    ),
                    None => access(
                        &op,
                        frame,
                        &mut *env.memory,
                        &mut *env.mmu,
                        &mut *env.reservation,
                        &*env.state,
                    ),
                }
            };
            match done {
                Ok(()) => {
                    env.fill(&op, address);
                    if !is_load(op.code) {
                        env.look();
                    }
                    0
                }
                Err(trap) => {
                    env.failed = Some(trap);
                    LEAVE + op.imm
                }
            }
        }
    }
}

/// A pure helper call of compiled code (H12): `index` is the call in the
/// block.
///
/// # Safety
/// As for `thunk`.
unsafe extern "sysv64" fn pure_call(_env: *mut c_void, index: u64, tag: *mut c_void) -> u64 {
    // SAFETY: the caller's promise.
    let compiled = unsafe { &mut *tag.cast::<Compiled>() };
    // SAFETY: the block lives in the store while its code runs.
    let owner = unsafe { &*compiled.owner };
    owner.calls[index as usize].run(compiled.frame_mut());
    0
}

/// A call of compiled code that is an effect of the block (phase 3c C2,
/// H1): an instruction of A or a CSR read, `index` the call in the block.
///
/// # Safety
/// As for `thunk`.
unsafe extern "sysv64" fn effect_call<M: Memory>(
    env: *mut c_void,
    index: u64,
    tag: *mut c_void,
) -> u64 {
    // SAFETY: the caller's promise.
    let (env, compiled) = unsafe { (&mut *env.cast::<Env<M>>(), &mut *tag.cast::<Compiled>()) };
    // SAFETY: as above.
    unsafe { run_call(env, compiled, index as usize) }
}

/// Run the call `index` of the block of `compiled` on its frame, as the
/// interpreter does (`Call::effect`): 0, or `LEAVE` and the exit of an
/// instruction of A whose access was refused, with its exception in
/// `env.failed`.
///
/// # Safety
/// As for `thunk`: `compiled` is the block whose code runs.
unsafe fn run_call<M: Memory>(env: &mut Env<M>, compiled: &mut Compiled, index: usize) -> u64 {
    // SAFETY: the block lives in the store while its code runs.
    let owner = unsafe { &*compiled.owner };
    let call = &owner.calls[index];
    // SAFETY: as in `Env::look`.
    let (memory, mmu, state, reservation) = unsafe {
        (
            &mut *env.memory,
            &mut *env.mmu,
            &*env.state,
            &mut *env.reservation,
        )
    };
    match call.effect(compiled.frame_mut(), memory, mmu, reservation, state) {
        Ok(()) => {
            if let Callee::Atomic { .. } = call.callee {
                // A store of the hart keeps its reservation through the
                // memory (`own_write`): from an `lr` on, the stores of the
                // run go through the thunk, as for a run entered with one,
                // and from the `sc` that ends it they are inline again.
                if env.inline && !env.context.is_null() {
                    let writes = if reservation.is_some() {
                        jit::tlb::EMPTY_TABLE.as_ptr()
                    } else {
                        // SAFETY: as in `Env::look`.
                        unsafe { &*env.fast }.table(env.level, true)
                    };
                    // SAFETY: the context of the run, which compiled code
                    // reads the table from at each access.
                    unsafe { (*env.context).writes = writes };
                }
                env.look();
            }
            0
        }
        Err(trap) => {
            env.failed = Some(trap);
            match call.callee {
                Callee::Atomic { exit, .. } => LEAVE + exit as u64,
                _ => HOST_ERROR,
            }
        }
    }
}

/// Serve a miss of the jump cache from the block store (3e card J10): the
/// code of the block at the PC of the slots in the context of the run, when
/// it is compiled and its stamp holds. 0: the run leaves with `LOOKUP`.
///
/// # Safety
/// As for `thunk`.
unsafe fn serve<M: Memory>(env: &mut Env<M>) -> u64 {
    // SAFETY: as in `Env::look`.
    let (memory, mmu, state, blocks, jit) = unsafe {
        (
            &mut *env.memory,
            &mut *env.mmu,
            &*env.state,
            &*env.blocks,
            &*env.jit,
        )
    };
    if code_mark(memory, env.watched) != env.mark {
        return 0;
    }
    // SAFETY: the slots of the run.
    let pc = unsafe { *env.slots.add(PC_SLOT) } as u64;
    let width = if pc.is_multiple_of(4) { 4 } else { 2 };
    let Ok(fetched) = mmu.translate(memory, state, pc, width, Kind::Fetch, state.privilege) else {
        return 0;
    };
    if !fetched.page_uniform {
        return 0;
    }
    let current = Current {
        blocks,
        memory,
        mark: (env.mark, env.watched),
    };
    let key = (fetched.address, BLOCK_LIMIT, env.key);
    let code = run::serve(
        &current,
        jit,
        &key,
        pc,
        u64::from(env.key),
        jit::SPAN_UNKNOWN,
    );
    env.served += u64::from(code != 0);
    code
}

impl<M: Memory> Cpu<M> {
    /// Before a run: follow what changed since the last one (G8b, G8c,
    /// G8f).
    fn settle(&mut self) {
        let Some(forms) = self.forms.as_mut() else {
            return;
        };
        let mapping = self.memory.host_mapping();
        // Under the replay check every access goes through the thunk, which
        // logs it.
        let kind = if self.jit_check {
            jit::Memory::Thunk
        } else {
            memory_kind(&self.memory)
        };
        if mapping != forms.mapping || kind != forms.jit.memory() {
            forms.counts.drops_memory += 1;
            forms.mapping = mapping;
            forms.fast.flush();
            forms.fast_keys = [None; 2];
            forms.sum_pages = Some(Vec::new());
            forms.jit.set_memory(kind);
        }
        let mark = code_mark(&self.memory, forms.watched);
        if mark != forms.mark {
            forms.mark = mark;
            forms.jit.unlink_all();
            forms.links.forget();
            forms.counts.epochs += 1;
        }
        let epoch = self.mmu.epoch();
        // The link that the last run left holds under the epoch of its exit
        // only (`run::Links`): the epoch moves at every `sfence.vma`.
        forms.mmu_epoch = epoch;
        let fences = self.mmu.take_fences();
        let mut jumps_cleared = false;
        let clear_jumps = |forms: &mut Forms, mmu: &mut mmu::Mmu| {
            forms.jit.clear_jumps();
            forms.counts.jump_clears += 1;
            mmu.forget_code_mappings();
        };
        if fences.all {
            forms.counts.drops_epoch += 1;
            forms.fast.flush();
            clear_jumps(forms, &mut self.mmu);
            jumps_cleared = true;
        } else if !fences.is_empty() {
            for &space in &fences.spaces {
                forms.counts.drops_space += 1;
                forms.fast.drop_space(space);
            }
            if !fences.spaces.is_empty() {
                clear_jumps(forms, &mut self.mmu);
                jumps_cleared = true;
            }
            for &page in &fences.pages {
                forms.counts.drops_page += 1;
                let number = page >> 12 & mmu::SFENCE_PAGE_BITS;
                forms.fast.flush_page(number, mmu::SFENCE_PAGE_BITS);
                if jumps_cleared {
                    continue;
                }
                if self.mmu.code_mapping_holds(page) {
                    clear_jumps(forms, &mut self.mmu);
                    jumps_cleared = true;
                } else {
                    forms.jit.drop_jump_page(page);
                    forms.counts.jump_pages += 1;
                }
            }
        }
        let satp = self.state.csr.satp;
        if satp != forms.satp {
            let asid = (satp >> 44) as u16;
            let (mode, old_mode) = (satp >> 60, forms.satp >> 60);
            if mode != old_mode {
                // Entries made in Bare serve only in Bare, and the others
                // only under a translation, in every space.
                if forms.satp != NO_SATP {
                    forms.counts.drops_satp += 1;
                }
                forms.fast.flush();
                forms.fast.switch(asid);
                if !jumps_cleared {
                    clear_jumps(forms, &mut self.mmu);
                }
            } else if asid != (forms.satp >> 44) as u16 {
                // Each set keeps the entries of its space (H2b).
                forms.counts.switches += 1;
                forms.fast.switch(asid);
            } else {
                // A new root under the same ASID: its entries that are not
                // global are those of another space now.
                forms.counts.drops_satp += 1;
                forms.fast.drop_local();
                if !jumps_cleared {
                    clear_jumps(forms, &mut self.mmu);
                }
            }
            forms.jit.set_jump_space(asid.into());
            forms.satp = satp;
        }
        // Each level keeps its entries across a change of level (H2a).
        let privilege = mmu::data_privilege(&self.state);
        let level = usize::from(privilege != Privilege::User);
        let key = FastKey {
            privilege: privilege as u8,
            mxr: self.state.mstatus & mstatus::MXR != 0,
        };
        if forms.fast_keys[level] != Some(key) {
            if forms.fast_keys[level].is_some() {
                forms.counts.drops_level += 1;
                forms.fast.flush_level(level);
                if level == 1 {
                    forms.sum_pages = Some(Vec::new());
                }
            }
            forms.fast_keys[level] = Some(key);
        }
        // The pages of U-mode that S-mode reached under SUM go with it.
        if self.state.mstatus & mstatus::SUM == 0
            && forms
                .sum_pages
                .as_ref()
                .is_none_or(|pages| !pages.is_empty())
        {
            forms.counts.drops_sum += 1;
            match forms.sum_pages.take() {
                Some(pages) => {
                    for page in pages {
                        forms.fast.flush_page(page >> 12, u64::MAX);
                    }
                }
                None => forms.fast.flush_level(1),
            }
            forms.sum_pages = Some(Vec::new());
        }
    }

    /// Run the block of `key`, the block at the PC, as compiled code, and
    /// the blocks that it chains to, within `budget` steps. `None`: it has
    /// no compiled form, and the interpreter runs it.
    pub(super) fn run_compiled(&mut self, key: BlockKey, budget: u64) -> Option<Outcome> {
        if self.forms.is_none() {
            match Forms::new(&self.memory) {
                Ok(mut forms) => {
                    forms.seed_defect(self.jit_defect);
                    if self.jit_counting {
                        forms.count();
                    }
                    self.forms = Some(Box::new(forms));
                }
                Err(error) => {
                    self.jit_error = Some(format!("the JIT does not start: {error}"));
                    self.jit_on = false;
                    return None;
                }
            }
        }
        self.settle();
        let forms = self.forms.as_mut()?;
        let block = self.blocks.get_mut(&key)?;
        if !block.watched {
            return None;
        }
        let current = block
            .compiled
            .as_ref()
            .is_some_and(|compiled| compiled.entry.is_none_or(|entry| forms.jit.current(&entry)));
        if !current {
            // A block that the JIT does not take keeps a form without code,
            // so that it is not tried again.
            let owner: *const Translated = &*block;
            let started = std::time::Instant::now();
            let made = compile::<M>(&mut forms.jit, &mut forms.shape, block, key.2);
            self.stats.compile_ns += started.elapsed().as_nanos() as u64;
            self.stats.compiles += 1;
            block.compiled = Some(made.unwrap_or_else(|| Box::new(Compiled::none(owner))));
        }
        let block_atomic = block.atomic;
        let compiled: *mut Compiled = &mut **block.compiled.as_mut()?;
        // SAFETY: the block lives in the store for the whole run.
        let entry = unsafe { (*compiled).entry }?;
        let pc = self.state.pc;
        let marks = (forms.mark, forms.mmu_epoch);
        if let Some(pending) = forms.links.take() {
            forms.links.link(
                &mut forms.jit,
                pending,
                &entry,
                pc,
                u64::from(key.2),
                marks,
                jit::SPAN_UNKNOWN,
            );
        }
        // This core keeps the mappings of its fetches itself
        // (`Mmu::code_mapping_holds`).
        forms
            .jit
            .fill(pc, u64::from(key.2), jit::SPAN_UNKNOWN, &entry);

        let state = &mut self.state;
        for (slot, value) in forms.slots.iter_mut().enumerate() {
            *value = u128::from(state.slot(slot));
        }
        let privilege = mmu::data_privilege(state);
        let level = usize::from(privilege != Privilege::User);
        let inline = forms.jit.memory() == jit::Memory::Inline;
        // A checked run runs its block alone, from a copy of what the
        // interpreter starts from (O2).
        // SAFETY: as above.
        let checked = self.jit_check
            && !block_atomic
            && run::check_due(unsafe { &mut *compiled }, CHECK_RUNS);
        let before = checked.then(|| (self.state.clone(), self.mmu.clone(), self.reservation));
        if self.jit_check {
            // The run and its replay read one value of `time`.
            self.lines.hold(checked);
        }
        let run_budget = run::budget(if checked {
            // SAFETY: as above.
            u64::from(unsafe { (*compiled).instructions })
        } else {
            budget.min(CHUNK)
        });
        let mut env = Env::<M> {
            memory: &mut self.memory,
            mmu: &mut self.mmu,
            state: &self.state,
            reservation: &mut self.reservation,
            blocks: &self.blocks,
            jit: &forms.jit,
            fast: &mut *forms.fast,
            sum_pages: &mut forms.sum_pages,
            slots: forms.slots.as_ptr(),
            lines: &*self.lines,
            context: std::ptr::null_mut(),
            key: key.2,
            level,
            inline,
            watched: forms.watched,
            mark: forms.mark,
            pending_lines: self.lines.pending(),
            log: checked.then(Vec::new),
            failed: None,
            served: 0,
            misses: 0,
            kicks: 0,
        };
        let env_pointer = &raw mut env;
        let mut context =
            forms
                .jit
                .context(run_budget, thunk::<M> as jit::Thunk, env_pointer.cast());
        if inline {
            context.reads = forms.fast.table(level, false);
            context.writes = if self.reservation.is_some() {
                jit::tlb::EMPTY_TABLE.as_ptr()
            } else {
                forms.fast.table(level, true)
            };
        }
        let bind = |context| {
            // SAFETY: `env` lives to the end of the run, and nothing holds a
            // reference into it here.
            unsafe { (*env_pointer).context = context };
        };
        // SAFETY: the entry is current, its frame and its tag are those of
        // `compiled`, which lives in the store, the slots are the hart's,
        // and every block that a link or the jump cache reaches is in the
        // store too: a block is unlinked before it leaves.
        let entered = unsafe {
            run::enter(
                &forms.jit,
                compiled,
                &entry,
                forms.slots.as_mut_ptr(),
                (*compiled).frame,
                context,
                None,
                bind,
            )
        };
        let taken = entered.taken;
        forms.counts.runs += 1;
        forms.counts.chained += entered.chained;
        forms.counts.hits += entered.hits;
        forms.counts.served += env.served;
        forms.counts.misses += env.misses;
        forms.counts.inline += entered.accesses.saturating_sub(env.misses);
        forms.counts.kicks += env.kicks;
        let failed = env.failed.take();
        let log = env.log.take();
        for slot in 1..SLOTS {
            self.state.set_slot(slot, forms.slots[slot] as u64);
        }
        self.state.pc = forms.slots[PC_SLOT] as u64;
        let pending = entered.pending(&forms.jit, self.state.pc, u64::from(key.2));
        forms.links.leave(pending, marks);
        // SAFETY: the block that ran last, in the store.
        let last = unsafe { &*entered.last };
        // SAFETY: its block, which owns it, in the store.
        let owner = unsafe { &*last.owner };
        match entered.exit {
            Exit::Budget if taken == 0 => {
                // The head of the first block found the budget too small: the
                // interpreter runs it.
                return None;
            }
            Exit::Done | Exit::Budget | Exit::Lookup | Exit::Chain(_) => {}
            Exit::Left(code) if code >= LEAVE => {
                forms.counts.leaves += 1;
                let exit = &owner.exits[(code - LEAVE) as usize];
                for (register, place) in owner.writes(exit) {
                    self.state
                        .set_slot(usize::from(*register), place.read(&owner.frame) as u64);
                }
                let completed = taken - (last.instructions - exit.completed);
                // A leave writes no PC: the slot holds the virtual PC at
                // the entry of the block that left (H3a, R1).
                self.state.pc = exit.next_pc(&owner.frame, self.state.pc);
                if let Some(before) = before {
                    self.check(compiled, before, log, (code - LEAVE) as usize, failed);
                }
                self.retire(u64::from(completed));
                return Some(match &exit.next {
                    LoweredNext::Stop { stop, .. } => {
                        self.pending = failed;
                        self.stop(self.state.pc, *stop, completed, budget, exit.completed == 0)
                    }
                    _ => Outcome::Steps(completed),
                });
            }
            other => panic!("compiled code left with {other:?} at {:#x}", self.state.pc),
        }
        if let Some(before) = before {
            // SAFETY: as above.
            let exit = unsafe { (*(*compiled).owner).last };
            self.check(compiled, before, log, exit, None);
        }
        self.retire(u64::from(taken));
        if entered.exit == Exit::Done
            && let LoweredNext::Stop { stop, .. } = &owner.exits[owner.last].next
        {
            // The emitter moved the PC to the stop (`NextPc::Fixed`).
            return Some(self.stop(self.state.pc, *stop, taken, budget, false));
        }
        Some(Outcome::Steps(taken))
    }
}

impl<M: Memory> Cpu<M> {
    /// Compare the checked run of `compiled`, which left through `exit`
    /// with the exception `failed`, with the interpreter (O2). The state of
    /// the hart is the one after the exit.
    fn check(
        &mut self,
        compiled: *mut Compiled,
        before: (State, mmu::Mmu, Option<super::Reservation>),
        log: Option<Vec<Event>>,
        exit: usize,
        failed: Option<crate::trap::Trap>,
    ) {
        // SAFETY: the block lives in the store.
        let compiled = unsafe { &mut *compiled };
        if let Some(forms) = self.forms.as_mut() {
            forms.counts.checked += 1;
        }
        let (state, mmu, reservation) = before;
        let pc = state.pc;
        // SAFETY: as above.
        let owner = unsafe { &*compiled.owner };
        let ran = check::Ran {
            state: &self.state,
            exit,
            failed,
        };
        if let Err(differences) = check::replay(
            owner,
            state,
            mmu,
            reservation,
            &log.unwrap_or_default(),
            &ran,
        ) {
            panic!("the replay check of the compiled block at {pc:#x} differs:\n{differences}");
        }
        self.lines.hold(false);
    }
}
