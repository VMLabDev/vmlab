//! The run loop of the riscv64 core (DESIGN.md G8f): translate a block, lower
//! it into the pre-decoded block form of `vmlab-hv-tcg-ir` (3d M6, 3e H15),
//! run it, write the registers back, and take the traps. The FP helpers of
//! card C3 run as the `Call` operations of a block, and its guards as
//! `Guard`. Card C8 runs a block that the store keeps as compiled code
//! where the JIT forms are on (`jit`), and keeps this loop for the rest and
//! for the replay check (`check`).
//!
//! Card C2 adds the A extension (G9): `lr` and `sc` on the reservation of
//! the hart and the memory's reservation generations, an AMO as one
//! compare-and-store against the writes of every other hart. The misaligned
//! stores are made as the model makes them (`store`). Since phase 3c C2
//! (DESIGN.md H1) an instruction of A is an effect of its block (`atomic`,
//! `Callee::Atomic`), which the interpreter runs and compiled code calls
//! directly, and so are the store-before-load `fence` and the reads of the
//! CSRs of `lift::csr_in_block`; a block that starts at a stop that remains
//! runs that stop at once (`run_block`).
//!
//! Card C4 adds M, S and U (G4 to G7): every load, store, AMO and fetch is
//! translated on the TLBs of `mmu` with PMP at the fill, an access that
//! crosses a page under translation is two accesses, the traps are taken
//! (`trap`), the CSR accesses other than the FP ones, `mret`, `sret`, `wfi`
//! and `sfence.vma` end their block and run here (G3d), the interrupt lines
//! are looked at between two blocks. Phase 3c card C4 finds a block by
//! its physical PC alone (DESIGN.md H3): a block computes every PC from
//! the PC at its entry, so it serves its code at every virtual address
//! that maps it, after the fetch at that address was checked. One call of `step` is one step of the model: an
//! instruction, a trap, an interrupt taken, or a wait in `wfi`, and
//! `mcycle` counts each, as the model's clock does.
//!
//! Sources read: L1 (sail-riscv: the `LOADRES`, `STORECON` and `AMO`
//! clauses of `execute`, `vmem_read_addr`, `vmem_write_addr`, the
//! reservation of the platform as `oracle.cpp` of the toolchain serves it,
//! and from card C4 `step.sail`, `fetch.sail`, `zicsr_insts.sail`,
//! `base_insts.sail` for `WFI` and `SFENCE_VMA`, `counters.sail`) and L2
//! (volume I, "A" Extension for Atomic Instructions, "Zicsr"; volume II).

use crate::csr::{self, number};
use crate::decode::{self, Mnemonic};
use crate::lift::{self, Builder, Next, Stop};
use crate::mmu::{self, Mmu};
use crate::pmp::Kind;
use crate::state::{Privilege, State};
use crate::trap::{self, Exception, Lines, Trap};
use std::hash::Hasher;
use std::sync::Arc;
use vmlab_hv_tcg::{CodeStamp, Memory};

mod check;
mod jit;
mod stats;
mod store;
pub use jit::JitCounts;
pub use stats::{CsrCounts, RUN_BUCKETS, STOP_KIND_NAMES, STOP_KINDS, Stats, StopKind, run_bucket};
pub use store::DEFAULT_BUDGET as DEFAULT_STORE_BUDGET;
use vmlab_hv_tcg_ir::block::{self, Code, FIRST_EFFECT, Generic, Lowering, Op, Place};
use vmlab_hv_tcg_ir::native::block::Event;
use vmlab_hv_tcg_ir::native::{Graph, HelperFn, Operation, ScalarId, ScalarType, dce, schedule};
/// A defect that a test puts into the JIT (`Cpu::seed_jit_defect`).
pub use vmlab_hv_tcg_jit::Defect as JitDefect;

/// The most instructions in one block.
pub const BLOCK_LIMIT: u32 = 64;
const PAGE: u64 = 4096;

/// Why `run` returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    /// The budget of steps is used.
    Budget,
    /// The hart waits in `wfi` with no enabled interrupt pending (G4): the
    /// vCPU loop halts until a line changes.
    Wait,
    /// With `trap_exits` set: the instruction at the PC raises this
    /// exception. It has not run, and no trap was entered.
    Trap(Trap),
}

/// Where an exit goes (`lift::Next`): every PC that a block holds is a
/// distance from the PC at its entry but that of `jalr` (phase 3c H3a).
#[derive(Clone, Debug)]
enum LoweredNext {
    Pc(Place),
    Relative(Place),
    Stop { distance: u64, stop: Stop },
}

/// The most arguments of a helper.
const CALL_ARGUMENTS: usize = 8;

/// What the `Code::Call` of a block runs.
#[derive(Clone, Copy, Debug)]
enum Callee {
    /// A pure helper.
    Pure(fn(&[u128]) -> u128),
    /// The instruction of A `mnemonic` (phase 3c C2, H1a): the address and
    /// the source in the arguments, the value of `rd` in the result. A
    /// refused access leaves through the exit `exit`.
    Atomic { mnemonic: Mnemonic, exit: usize },
    /// A full fence of the host (H1b).
    Fence,
    /// A read of the CSR of this number from the state of the hart (H1c).
    Csr(u16),
}

/// One helper call or effect of a block, at the place of its `Code::Call`.
/// Its arguments are in place, so that a call takes no list of its own
/// (phase 3c C6).
#[derive(Clone, Copy, Debug)]
struct Call {
    callee: Callee,
    places: [Place; CALL_ARGUMENTS],
    /// The arguments in `places`.
    arity: u8,
    /// None for a fence.
    result: Option<Place>,
    /// The mask of the type of the result.
    mask: u128,
}

impl Call {
    fn new(callee: Callee, args: &[Place], result: Option<Place>, mask: u128) -> Self {
        assert!(
            args.len() <= CALL_ARGUMENTS,
            "a helper with too many arguments"
        );
        let mut places = [Place::default(); CALL_ARGUMENTS];
        places[..args.len()].copy_from_slice(args);
        Self {
            callee,
            places,
            arity: args.len() as u8,
            result,
            mask,
        }
    }

    /// The places of its arguments.
    fn args(&self) -> &[Place] {
        &self.places[..usize::from(self.arity)]
    }

    /// Run a pure helper call.
    fn run(&self, frame: &mut [u64]) {
        let Callee::Pure(function) = self.callee else {
            unreachable!("not a pure helper call: {:?}", self.callee);
        };
        let mut args = [0u128; CALL_ARGUMENTS];
        for (arg, place) in args.iter_mut().zip(self.args()) {
            *arg = place.read(frame);
        }
        let value = function(&args[..self.args().len()]) & self.mask;
        if let Some(result) = self.result {
            result.write(frame, value);
        }
    }

    /// Run the call on `frame`, whatever it is: the interpreter and
    /// compiled code both run an effect through here. `Err`: the access of
    /// an instruction of A was refused, and the block leaves through its
    /// exit (`Callee::Atomic`).
    fn effect<M: Memory>(
        &self,
        frame: &mut [u64],
        memory: &mut M,
        mmu: &mut Mmu,
        reservation: &mut Option<Reservation>,
        state: &State,
    ) -> Result<(), Trap> {
        let value = match self.callee {
            Callee::Pure(_) => {
                self.run(frame);
                return Ok(());
            }
            Callee::Atomic { mnemonic, .. } => {
                let address = self.places[0].read(frame) as u64;
                let source = self.places[1].read(frame) as u64;
                atomic(memory, mmu, state, reservation, mnemonic, address, source)?
            }
            Callee::Fence => {
                std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
                return Ok(());
            }
            Callee::Csr(number) => csr::read(state, number, 0),
        };
        if let Some(result) = self.result {
            result.write(frame, u128::from(value));
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
struct LoweredExit {
    /// The register slots that the exit writes (`state::REGISTER_FILE`):
    /// a range of `Translated::writes`, so that the exits of a block take
    /// one list together (phase 3c C6).
    writes: (u32, u32),
    next: LoweredNext,
    completed: u32,
}

impl LoweredExit {
    /// The next PC of the exit of the block entered at the virtual `entry`,
    /// whose words are in `frame`: for a stop, the PC of the instruction
    /// that the loop runs.
    fn next_pc(&self, frame: &[u64], entry: u64) -> u64 {
        match &self.next {
            LoweredNext::Pc(place) => place.read(frame) as u64,
            LoweredNext::Relative(place) => entry.wrapping_add(place.read(frame) as u64),
            LoweredNext::Stop { distance, .. } => entry.wrapping_add(*distance),
        }
    }
}

/// One translated block in the block form. It holds no virtual address
/// (phase 3c H3a): the store keeps it by its physical PC, and it serves its
/// code at every virtual address that maps it.
#[derive(Debug)]
struct Translated {
    frame: Vec<u64>,
    ops: Vec<Op>,
    generics: Vec<Generic>,
    calls: Vec<Call>,
    inputs: Vec<(Place, u8)>,
    exits: Vec<LoweredExit>,
    /// The writes of every exit, each exit's in its range.
    writes: Vec<(u8, Place)>,
    /// The exit after the last operation.
    last: usize,
    /// The physical guest code that it was translated from.
    start: u64,
    len: u64,
    stamp: Option<CodeStamp>,
    /// The bits of its first instruction.
    first: u32,
    /// Whether it may be kept: not when an instruction crosses into a
    /// second page, whose translation the key does not name, and not on a
    /// page that PMP does not give one answer.
    keep: bool,
    /// It ends at `fence.i`: its compiled form goes to no block itself, so
    /// that the loop looks at the code stamps first (G8c).
    fence: bool,
    /// The watch word of its page held from before its stamp to after its
    /// bytes were read (`Memory::watch_code`), or the memory has none: a
    /// write into it from now on moves the code mark that the compiled
    /// forms follow (G8f). Only such a block is compiled.
    watched: bool,
    /// Its compiled form (G8), once the JIT ran it.
    compiled: Option<Box<jit::Compiled>>,
    /// The code mark (and whether the memory was watched) under which a
    /// served miss of the jump cache last saw its stamp hold (phase 3c
    /// card C3, DESIGN.md H2d): under the same mark no write ended code
    /// since, so the stamp still holds.
    checked: std::cell::Cell<Option<(u64, bool)>>,
    /// It holds an instruction of A: the replay check (O2) does not run it,
    /// its memory of a replay having no reservation to replay.
    atomic: bool,
    /// The times the loop ran it, by the interpreter or by entering its
    /// compiled code, and the misses of the jump cache served with it; not
    /// the runs that a linked jump or a hit of the jump cache made inside
    /// compiled code (`Stats::dropped_runs`).
    runs: std::cell::Cell<u32>,
    /// The window of the store that it was last used in (`store::Store`).
    seen: std::cell::Cell<u32>,
    /// The bytes that it holds, itself, its lists and its compiled form,
    /// for the bound of the store (`Translated::measure`).
    bytes: usize,
}

impl Translated {
    /// The bytes that the block holds for the bound of the store: itself,
    /// its entry in the store, the lists that it owns and its compiled form
    /// (which shares its frame and its operations, H4b), but not the code
    /// in the region of the JIT, which has its own bound.
    fn measure(&self) -> usize {
        use std::mem::size_of;
        size_of::<Self>()
            + size_of::<(jit::BlockKey, Box<Self>)>()
            + jit::COMPILED_BYTES
            + self.frame.capacity() * size_of::<u64>()
            + self.ops.capacity() * size_of::<Op>()
            + self.generics.capacity() * size_of::<Generic>()
            + self.calls.capacity() * size_of::<Call>()
            + self.inputs.capacity() * size_of::<(Place, u8)>()
            + self.exits.capacity() * size_of::<LoweredExit>()
            + self.writes.capacity() * size_of::<(u8, Place)>()
    }

    /// The bytes of `measure`, as the store counts them.
    fn bytes(&self) -> usize {
        self.bytes
    }
}

impl Translated {
    /// The register slots that the exit `exit` writes, with their places.
    fn writes(&self, exit: &LoweredExit) -> &[(u8, Place)] {
        &self.writes[exit.writes.0 as usize..exit.writes.1 as usize]
    }
}

/// The buffers of a translation, which the hart keeps from one block to
/// the next (phase 3c C6, DESIGN.md H5a, as 3e DESIGN.md J11 for aarch64):
/// the block that the lifter fills and the lists of the writes of its
/// exits, the pruning, the lowering, and the lists that `lower` gathers.
/// Once they have grown to the size of the blocks, a translation makes heap
/// calls only for the lists that the block it makes keeps.
#[derive(Default)]
struct Translator {
    block: vmlab_hv_tcg_ir::native::block::BlockOf<lift::RvExit>,
    spare: lift::builder::Spare,
    prune: dce::PruneBuffers,
    lowering: Lowering,
    seen: Vec<bool>,
    roots: Vec<ScalarId>,
    scheduled: Vec<ScalarId>,
    inputs: Vec<(Place, u8)>,
    calls: Vec<Call>,
    exits: Vec<LoweredExit>,
    writes: Vec<(u8, Place)>,
}

impl Translator {
    /// Take back the block of the lifter, and the lists of its exits, for
    /// the next translation.
    fn recycle(
        &mut self,
        mut block: vmlab_hv_tcg_ir::native::block::BlockOf<lift::RvExit>,
        mut spare: lift::builder::Spare,
    ) {
        spare.keep(&mut block);
        block.clear();
        self.block = block;
        self.spare = spare;
    }
}

/// The bytes of a reservation set of the model of `rv64-3b.json`: its
/// `reservation_set_size_exp` of 3. An `sc` whose address is in the set of
/// the last `lr` matches the reservation (`require_exact_reservation_addr`
/// false).
pub const RESERVATION_SET: u64 = 8;

/// The reservation of a hart: what its last `lr` read, and the write
/// generation of the memory's reservation granules at that read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reservation {
    /// The physical address and the size of the `lr`.
    pub address: u64,
    pub len: usize,
    pub generation: u64,
    /// The bytes that the `lr` read, as this hart's own stores since left
    /// them (`own_write`): the value that an `sc` at the same address and
    /// size exchanges against (C10).
    pub value: [u8; 8],
}

impl Reservation {
    fn set(&self) -> u64 {
        self.address & !(RESERVATION_SET - 1)
    }
}

/// The hasher of the block keys: the keys are addresses, so a multiply and
/// a fold mix them well enough, and far faster than SipHash.
#[derive(Default)]
struct KeyHasher(u64);

impl Hasher for KeyHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.write_u64(u64::from(*byte));
        }
    }

    fn write_u64(&mut self, value: u64) {
        let mixed = (self.0 ^ value).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        self.0 = mixed ^ (mixed >> 29);
    }

    fn write_u32(&mut self, value: u32) {
        self.write_u64(u64::from(value));
    }
}

/// The block store of a hart, with its bound (phase 3c H4a).
type Blocks = store::Store;

/// What the guest asked for that this hart does not have (DESIGN.md G3e):
/// it took the Illegal Instruction exception, as the architecture says, and
/// the VMM logs each kind once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Unknown {
    /// An encoding outside G2, 16 or 32 bits.
    Encoding(u32),
    /// An access of a CSR number without a row in `csr::TABLE`.
    Csr { number: u16, write: bool },
}

impl std::fmt::Display for Unknown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Encoding(word) => write!(f, "illegal instruction {word:08x}"),
            Self::Csr { number, write } => write!(
                f,
                "{} of CSR {number:#05x}, which this hart does not have",
                if *write { "write" } else { "read" }
            ),
        }
    }
}

/// What one step or one block did.
enum Outcome {
    /// Steps of the model: instructions retired, a trap or an interrupt
    /// taken, a step of a wait.
    Steps(u32),
    Wait,
    Trap(Trap),
}

/// A riscv64 hart over the memory `M`.
pub struct Cpu<M> {
    pub state: State,
    pub memory: M,
    /// The reservation of the last `lr`, until an `sc` ends it. A store of
    /// this hart leaves it (`invalidate_on_same_hart_store` false), a write
    /// of another hart into its granules ends it.
    pub reservation: Option<Reservation>,
    pub mmu: Mmu,
    /// The interrupt inputs and the clock of the hart.
    pub lines: Arc<Lines>,
    /// The hart waits in `wfi`, whose PC it holds.
    pub waiting: bool,
    /// Return an exception from `run` and `step` instead of taking it: for
    /// flat programs that end at an `ecall`.
    pub trap_exits: bool,
    /// The blocks, by their physical PC, their limit and the key of their
    /// context (`jit::context_key`): one block serves its code at every
    /// virtual address that maps it (phase 3c H3b).
    blocks: Blocks,
    frame: Vec<u64>,
    /// The buffers of a translation (phase 3c C6).
    translator: Translator,
    /// Blocks translated since the CPU was made.
    pub translations: u64,
    /// Instructions retired since the CPU was made, whatever
    /// `mcountinhibit` says: the count of the windows of a boot and of the
    /// log of a pause. `minstret` stops when Linux's SBI PMU driver
    /// inhibits it, early in a boot (C10).
    pub executed: u64,
    /// The exception of the access that the last block exit refused.
    pending: Option<Trap>,
    /// The bits of the first instruction of the last block run, or `None`
    /// when the last step took an interrupt, waited, or failed its fetch.
    pub fetched: Option<u32>,
    /// Everything that the guest asked for and the hart does not have.
    pub unknown: std::collections::BTreeSet<Unknown>,
    /// The JIT forms are on (G8, `set_jit`).
    jit_on: bool,
    /// The run of a block at which the JIT compiles it (phase 3c H6,
    /// `set_compile_at`): its runs before it go to the interpreter.
    compile_at: u32,
    /// The replay check of the compiled blocks is on (O2, `set_jit_check`).
    jit_check: bool,
    /// The defect of the JIT of the tests of O2 (`seed_jit_defect`).
    jit_defect: JitDefect,
    /// `set_jit_counting`.
    jit_counting: bool,
    /// The JIT of the hart, made at its first compile.
    forms: Option<Box<jit::Forms>>,
    /// Why the JIT could not start, when it could not: the blocks then run
    /// in the interpreter, and the owner of the CPU logs it.
    pub jit_error: Option<String>,
    /// The address of the clock of `lines` that the blocks read (G7c).
    clock: u64,
    /// The counts of the JIT line (phase 3c C1).
    pub stats: Stats,
}

/// The run of a block at which the vCPU of a VM compiles it (phase 3c H6,
/// card C7). The exact runs per block of a Debian boot (the interpreter
/// alone) put 51 % of the blocks that the JIT compiles below 8 runs; at 8
/// a boot makes 48 % fewer compiles and half the code, and runs 0.06 % of
/// its instructions in the interpreter (VERIFICATION.md, card C7).
pub const VM_COMPILE_AT: u32 = 8;

/// The run of a block at which the vCPU of a VM compiles it:
/// `VMLAB_HV_RV64_COMPILE_AT` when it is a number above 0 (1 compiles
/// every block at its first run, as before card C7), else `VM_COMPILE_AT`.
pub fn vm_compile_at() -> u32 {
    std::env::var("VMLAB_HV_RV64_COMPILE_AT")
        .ok()
        .and_then(|value| value.trim().parse::<u32>().ok())
        .filter(|&runs| runs > 0)
        .unwrap_or(VM_COMPILE_AT)
}

impl<M: Memory> Cpu<M> {
    pub fn new(memory: M) -> Self {
        Self {
            state: State::default(),
            memory,
            reservation: None,
            mmu: Mmu::new(),
            lines: Lines::new(),
            waiting: false,
            trap_exits: false,
            blocks: store::Store::new(store::budget_from_environment()),
            frame: Vec::new(),
            translator: Translator::default(),
            translations: 0,
            executed: 0,
            pending: None,
            fetched: None,
            unknown: std::collections::BTreeSet::new(),
            jit_on: jit::on_from_environment(),
            compile_at: 1,
            jit_check: check::on_from_environment(),
            jit_defect: JitDefect::None,
            jit_counting: false,
            forms: None,
            jit_error: None,
            clock: 0,
            stats: Stats::default(),
        }
    }

    /// Drop every translation and every TLB entry.
    pub fn flush(&mut self) {
        if let Some(forms) = &mut self.forms {
            forms.forget();
        }
        for block in self.blocks.values() {
            self.stats.dropped(block.runs.get());
        }
        self.stats.forget();
        self.blocks.clear();
        self.mmu.flush();
    }

    /// Turn the JIT forms on or off (G8). On is the default unless
    /// `VMLAB_HV_JIT` is `0`, `off` or `false`. Off: every block runs in
    /// the interpreter of the block form.
    pub fn set_jit(&mut self, on: bool) {
        self.jit_on = on;
    }

    /// Compile a block at its run `runs` (phase 3c H6), from the next run
    /// on: the interpreter runs it before. 1, a compile at the first run,
    /// is the default of a `Cpu` (the tests and the lockstep compile every
    /// block); the vCPU of a VM takes `vm_compile_at`. 0 counts as 1.
    pub fn set_compile_at(&mut self, runs: u32) {
        self.compile_at = runs.max(1);
    }

    /// The run of a block at which the JIT compiles it (`set_compile_at`).
    pub fn compile_at(&self) -> u32 {
        self.compile_at
    }

    /// Turn the replay check of the compiled blocks on or off (O2): the
    /// first runs of every compiled block are replayed on the interpreter
    /// and compared, every access of them through the thunk. On when
    /// `VMLAB_HV_JIT_CHECK` is `1`. A difference panics: it is a defect of
    /// the JIT forms.
    pub fn set_jit_check(&mut self, on: bool) {
        self.jit_check = on;
    }

    /// Put `defect` into every block that the JIT compiles from now on: for
    /// the tests that show that the differential and the replay check catch
    /// a wrong form (3e DESIGN.md J2). A guest never runs with one.
    pub fn seed_jit_defect(&mut self, defect: JitDefect) {
        self.jit_defect = defect;
        if let Some(forms) = &mut self.forms {
            forms.seed_defect(defect);
        }
    }

    /// Let the blocks compiled from now on count their inline accesses and
    /// their exits to the next block, as `VMLAB_HV_JIT_COUNTS=1` does (card
    /// #3133). For tests.
    pub fn set_jit_counting(&mut self) {
        self.jit_counting = true;
        if let Some(forms) = &mut self.forms {
            forms.count();
        }
    }

    /// Whether the JIT forms are on.
    pub fn jit(&self) -> bool {
        self.jit_on
    }

    /// The counts of the JIT forms since the CPU was made.
    pub fn jit_counts(&self) -> JitCounts {
        self.forms
            .as_ref()
            .map(|forms| forms.counts())
            .unwrap_or_default()
    }

    /// The blocks in the store now.
    pub fn stored_blocks(&self) -> usize {
        self.blocks.len()
    }

    /// The bytes of the blocks in the store now (`Translated::measure`).
    pub fn stored_bytes(&self) -> usize {
        self.blocks.bytes()
    }

    /// The turns of the store since the CPU was made (phase 3c H4a): each
    /// dropped the blocks that did not run since the turn before.
    pub fn store_turns(&self) -> u64 {
        self.blocks.turns
    }

    /// The links and the entries of the jump cache that lead to code of a
    /// block that left the store, for the tests: there is never one.
    pub fn dangling_code(&self) -> usize {
        self.forms
            .as_ref()
            .map_or(0, |forms| forms.dangling(&self.blocks))
    }

    /// The bytes of the young generation of the store at which it turns:
    /// the store holds twice as much at most. `VMLAB_HV_JIT_STORE_MIB`
    /// sets it for a new CPU, else `DEFAULT_STORE_BUDGET`.
    pub fn store_budget(&self) -> usize {
        self.blocks.budget()
    }

    /// Set the budget of `store_budget`, from the next block on.
    pub fn set_store_budget(&mut self, bytes: usize) {
        self.blocks.set_budget(bytes);
    }

    /// The histogram of runs per block (`Stats::dropped_runs`): the blocks
    /// that left the store and those in it. It walks the store.
    pub fn run_histogram(&self) -> [u64; RUN_BUCKETS] {
        let mut histogram = self.stats.dropped_runs;
        for block in self.blocks.values() {
            let runs = block.runs.get();
            if runs > 0 {
                histogram[run_bucket(runs)] += 1;
            }
        }
        histogram
    }

    /// The counts of the JIT line of the vCPU (phase 3c C1), after `JIT: `:
    /// its start is the line of aarch64 (`bench/lib.py`'s `JIT_REPORT`),
    /// the rest what riscv64 counts. `histogram`: with the runs per block,
    /// which walks the store (the line at the end of a run).
    pub fn jit_line(&self, histogram: bool) -> String {
        use std::fmt::Write;
        let jit = self.jit_counts();
        let stats = &self.stats;
        let ms = |ns: u64| ns / 1_000_000;
        let kinds = |counts: &[u64; STOP_KINDS]| {
            STOP_KIND_NAMES
                .iter()
                .zip(counts)
                .map(|(name, count)| format!("{name} {count}"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let csrs = |counts: &CsrCounts| {
            let top = counts.top(8);
            if top.is_empty() {
                return "none".to_string();
            }
            top.iter()
                .map(|(number, count)| format!("{number:#05x} {count}"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut line = format!(
            "{} instructions, {} of them in the interpreter in {} blocks; {} blocks compiled, \
             {} refused, {} bytes of code, {} resets of the region, {} ms of compiling; \
             translations: {} blocks, {} aliases, {} of them in U-mode, {} ms; compiles: {}; \
             store: {} blocks, {} MB, {} turns; runs: {} of compiled code, {} chained, {} jump cache hits, \
             {} misses served, {} links, {} leaves, {} kicks, {} code marks; \
             fast TLB: {} inline accesses, {} misses, {} fills; \
             fast TLB drops: {} level, {} all, {} satp, {} memory, {} page, {} ASID, {} SUM; \
             fast TLB sets: {} switches; jump cache: {} clears, {} page drops; \
             sfence.vma: {} all, {} ASID, {} page, {} page and ASID; SBI timer: {} calls; \
             stops at a block head: {}; stops at a block end: {}; \
             CSR reads: {}; CSR writes: {}",
            self.executed,
            stats.interpreted_instructions,
            stats.interpreted_blocks,
            jit.compiled,
            jit.refused,
            jit.bytes,
            jit.resets,
            ms(stats.compile_ns),
            self.translations,
            stats.aliases,
            stats.aliases_user,
            ms(stats.translate_ns),
            stats.compiles,
            self.blocks.len(),
            self.blocks.bytes() >> 20,
            self.blocks.turns,
            jit.runs,
            jit.chained,
            jit.hits,
            jit.served,
            jit.links,
            jit.leaves,
            jit.kicks,
            jit.epochs,
            jit.inline,
            jit.misses,
            jit.fills,
            jit.drops_level,
            jit.drops_epoch,
            jit.drops_satp,
            jit.drops_memory,
            jit.drops_page,
            jit.drops_space,
            jit.drops_sum,
            jit.switches,
            jit.jump_clears,
            jit.jump_pages,
            stats.sfence_all,
            stats.sfence_asid,
            stats.sfence_page,
            stats.sfence_page_asid,
            stats.sbi_timer,
            kinds(&stats.stops_head),
            kinds(&stats.stops_end),
            csrs(&stats.csr_reads),
            csrs(&stats.csr_writes),
        );
        if histogram {
            let buckets: Vec<String> = self
                .run_histogram()
                .iter()
                .enumerate()
                .map(|(bucket, count)| {
                    let low = 1u64 << bucket;
                    if bucket + 1 == RUN_BUCKETS {
                        format!("{low}+ {count}")
                    } else if low == 1 {
                        format!("1 {count}")
                    } else {
                        format!("{low}-{} {count}", (low << 1) - 1)
                    }
                })
                .collect();
            let _ = write!(line, "; runs per block: {}", buckets.join(", "));
        }
        line
    }

    /// A block left the store: its compiled form is no code to go to.
    fn dropped(&mut self, old: &Translated) {
        self.stats.dropped(old.runs.get());
        if let (Some(forms), Some(compiled)) = (&mut self.forms, &old.compiled) {
            forms.drop_compiled(compiled);
        }
    }

    /// The blocks read the clock of `lines` by its address (G7c): new lines
    /// drop them.
    fn check_clock(&mut self) {
        let clock = self.lines.clock_address();
        if clock != self.clock {
            if self.clock != 0 {
                self.flush();
            }
            self.clock = clock;
        }
    }

    /// Run at most `budget` steps.
    pub fn run(&mut self, budget: u64) -> Exit {
        self.check_clock();
        let mut left = budget;
        while left > 0 {
            // A whole block where the budget allows one, else single steps:
            // two translations of an address at most.
            let limit = if left >= u64::from(BLOCK_LIMIT) {
                BLOCK_LIMIT
            } else {
                1
            };
            match self.advance(limit, false, left) {
                Outcome::Steps(steps) => left = left.saturating_sub(u64::from(steps.max(1))),
                Outcome::Wait => return Exit::Wait,
                Outcome::Trap(trap) => return Exit::Trap(trap),
            }
        }
        Exit::Budget
    }

    /// Make one step of the model: run one instruction, take a trap or an
    /// interrupt, or wait one step in `wfi`. `Some` with `trap_exits` set
    /// when the instruction at the PC raises an exception instead.
    pub fn step(&mut self) -> Option<Trap> {
        self.check_clock();
        match self.advance(1, true, 1) {
            Outcome::Trap(trap) => Some(trap),
            _ => None,
        }
    }

    /// Count `n` retired instructions in `mcycle` and `minstret`, as
    /// `mcountinhibit` allows.
    fn retire(&mut self, n: u64) {
        self.executed = self.executed.wrapping_add(n);
        let inhibit = self.state.csr.mcountinhibit;
        if inhibit & 1 == 0 {
            self.state.cycle = self.state.cycle.wrapping_add(n);
        }
        if inhibit & 4 == 0 {
            self.state.instret = self.state.instret.wrapping_add(n);
        }
    }

    /// One step of the model's clock that retires nothing.
    fn tick(&mut self) {
        if self.state.csr.mcountinhibit & 1 == 0 {
            self.state.cycle = self.state.cycle.wrapping_add(1);
        }
    }

    /// The exception `trap` of the instruction at the PC: taken, which is
    /// one step, or returned under `trap_exits`.
    fn raise(&mut self, trap: Trap, completed: u32) -> Outcome {
        if self.trap_exits {
            return Outcome::Trap(trap);
        }
        trap::take_exception(&mut self.state, trap);
        self.tick();
        Outcome::Steps(completed + 1)
    }

    fn advance(&mut self, limit: u32, stepping: bool, budget: u64) -> Outcome {
        self.fetched = None;
        let lines = self.lines.pending();
        trap::update_mip(&mut self.state, lines);
        // The common case: nothing pending that is enabled, no wait.
        if !self.waiting && csr::mip_with_platform(&self.state, lines) & self.state.csr.mie == 0 {
            return self.run_block(limit, budget);
        }
        if self.waiting {
            if trap::wakes(&self.state, lines) {
                // The `wfi` retires; the interrupt is taken at the next step.
                self.waiting = false;
                self.state.pc = self.state.pc.wrapping_add(4);
                self.retire(1);
                return Outcome::Steps(1);
            }
            if stepping {
                self.tick();
                return Outcome::Steps(1);
            }
            return Outcome::Wait;
        }
        if let Some((code, target)) = trap::pending_interrupt(&self.state, lines) {
            trap::take_interrupt(&mut self.state, code, target);
            self.tick();
            return Outcome::Steps(1);
        }
        self.run_block(limit, budget)
    }

    fn run_block(&mut self, limit: u32, budget: u64) -> Outcome {
        let pc = self.state.pc;
        let privilege = self.state.privilege;
        let width = if pc.is_multiple_of(4) { 4 } else { 2 };
        let fetched = match self.mmu.translate(
            &mut self.memory,
            &self.state,
            pc,
            width,
            Kind::Fetch,
            privilege,
        ) {
            Ok(fetched) => fetched,
            Err(trap) => return self.raise(trap, 0),
        };
        let physical = fetched.address;
        let limit = if fetched.page_uniform { limit } else { 1 };
        let context = jit::context_key(&self.state);
        // The fetch of the virtual PC was translated and checked above
        // (H3d); only the translation is shared between the virtual
        // addresses of one physical page.
        let key = (physical, limit, context);
        let current = self.blocks.get(&key).filter(|block| {
            block.stamp.is_some()
                && block.stamp == self.memory.code_stamp(block.start, block.len as usize)
        });
        let fresh;
        let block: *const Translated = if let Some(current) = current {
            current
        } else {
            self.stats.translated(pc, physical, context);
            let started = std::time::Instant::now();
            let translated = self.translate(pc, physical, limit, context);
            self.stats.translate_ns += started.elapsed().as_nanos() as u64;
            let block = match translated {
                Ok(block) => block,
                Err(trap) => return self.raise(trap, 0),
            };
            if block.keep && fetched.page_uniform {
                let block = Box::new(block);
                let kept: *const Translated = &*block;
                let stats = &mut self.stats;
                let forms = &mut self.forms;
                let inserted = self.blocks.insert(key, block, |old| {
                    stats.dropped(old.runs.get());
                    if let (Some(forms), Some(compiled)) = (&mut *forms, &old.compiled) {
                        forms.drop_left(compiled);
                    }
                });
                if let Some(old) = inserted.replaced {
                    self.dropped(&old);
                }
                // The store turned (H4a): blocks leave it from now on, each
                // unlinked before it is freed. The links that are left are
                // cut a few at each insert.
                if let Some(forms) = &mut self.forms {
                    if inserted.turned {
                        forms.retire_blocks();
                    } else {
                        forms.unlink_some();
                    }
                }
                kept
            } else {
                fresh = block;
                &fresh
            }
        };
        // SAFETY: the block is in the store or in `fresh`, and nothing below
        // inserts into the store or removes from it before it is used for
        // the last time.
        let block_ref = unsafe { &*block };
        block_ref.runs.set(block_ref.runs.get().saturating_add(1));
        self.fetched = Some(block_ref.first);
        // A block that starts at a stop has nothing to run before it (phase
        // 3c C2, H1d): the stop runs at once, without the interpreter and
        // without settling the JIT forms.
        let head = &block_ref.exits[block_ref.last];
        if head.completed == 0
            && let LoweredNext::Stop { distance, stop } = head.next
        {
            self.state.pc = pc.wrapping_add(distance);
            return self.stop(self.state.pc, stop, 0, budget, true);
        }
        // A block runs in the interpreter until its run `compile_at` (H6);
        // the runs that reach it while it has no code all come here, a
        // miss of the jump cache serving only a compiled block.
        if self.jit_on
            && block_ref.keep
            && fetched.page_uniform
            && block_ref.runs.get() >= self.compile_at
        {
            let key_block = key;
            if let Some(outcome) = self.run_compiled(key_block, budget) {
                return outcome;
            }
        }
        let mut frame = std::mem::take(&mut self.frame);
        let exit = interpret(
            block_ref,
            &mut frame,
            &self.state,
            &mut self.memory,
            &mut self.mmu,
            &mut self.reservation,
            &mut self.pending,
        );
        let exit = &block_ref.exits[exit];
        for (register, place) in block_ref.writes(exit) {
            self.state
                .set_slot(usize::from(*register), place.read(&frame) as u64);
        }
        let completed = exit.completed;
        self.stats.interpreted_blocks += 1;
        self.stats.interpreted_instructions += u64::from(completed);
        self.retire(u64::from(completed));
        self.state.pc = exit.next_pc(&frame, pc);
        let outcome = match &exit.next {
            LoweredNext::Stop { stop, .. } => {
                self.stop(self.state.pc, *stop, completed, budget, completed == 0)
            }
            _ => Outcome::Steps(completed),
        };
        self.frame = frame;
        outcome
    }

    /// Run the instruction at `pc` that ended a block, `stop`, after the
    /// `completed` steps of the block (and of the blocks chained before it)
    /// retired. Not when those steps used the budget: the instruction then
    /// waits for the next call, as the budget of the loop asks. `head`: the
    /// instruction is the first of its block (C1's counts).
    fn stop(&mut self, pc: u64, stop: Stop, completed: u32, budget: u64, head: bool) -> Outcome {
        if completed > 0 && u64::from(completed) >= budget {
            return Outcome::Steps(completed);
        }
        let result = match stop {
            Stop::System(raw) => self.system(raw, head),
            Stop::AccessFault { .. } => {
                self.stats.stop(StopKind::Fault, head);
                Err(self.pending.take().expect("a refused access"))
            }
            Stop::Ecall => {
                self.stats.stop(StopKind::Ecall, head);
                if self.state.privilege == Privilege::Supervisor {
                    self.stats
                        .supervisor_ecall(self.state.x[17], self.state.x[16]);
                }
                Err(Trap::new(trap::ecall(self.state.privilege), 0))
            }
            Stop::Ebreak => {
                self.stats.stop(StopKind::Ebreak, head);
                Err(Trap::new(Exception::Breakpoint, pc))
            }
            Stop::Illegal(raw) => {
                self.stats.stop(StopKind::Illegal, head);
                if decode::decode(raw as u16, (raw >> 16) as u16).mnemonic == Mnemonic::Illegal {
                    self.unknown.insert(Unknown::Encoding(raw));
                }
                Err(Trap::illegal(raw))
            }
        };
        match result {
            Ok(()) => Outcome::Steps(completed + 1),
            Err(trap) => self.raise(trap, completed),
        }
    }

    /// Run the CSR access, `mret`, `sret`, `wfi` or `sfence.vma` at the PC,
    /// whose bits are `raw`, as one step (G3d): `Err` with its exception.
    fn system(&mut self, raw: u32, head: bool) -> Result<(), Trap> {
        use Mnemonic::*;
        let insn = decode::decode(raw as u16, (raw >> 16) as u16);
        let kind = match insn.mnemonic {
            Mret | Sret => StopKind::Return,
            Wfi => StopKind::Wfi,
            SfenceVma => StopKind::SfenceVma,
            _ => StopKind::Csr,
        };
        self.stats.stop(kind, head);
        let illegal = Trap::illegal(raw);
        let privilege = self.state.privilege;
        match insn.mnemonic {
            Csrrw | Csrrs | Csrrc | Csrrwi | Csrrsi | Csrrci => self.csr(&insn, raw),
            Mret | Sret => {
                let returned = if insn.mnemonic == Mret {
                    trap::mret(&mut self.state)
                } else {
                    trap::sret(&mut self.state)
                };
                if !returned {
                    return Err(illegal);
                }
                self.retire(1);
                Ok(())
            }
            Wfi => {
                // `wfi_available_to_user_mode` false. In M and S the hart
                // waits, also under TW: the model checks TW only when a
                // wait times out, which a lockstep never asks of it.
                if privilege == Privilege::User {
                    return Err(illegal);
                }
                self.waiting = true;
                self.tick();
                Ok(())
            }
            SfenceVma => {
                if privilege == Privilege::User
                    || (privilege == Privilege::Supervisor
                        && self.state.mstatus & csr::mstatus::TVM != 0)
                {
                    return Err(illegal);
                }
                let address = (insn.rs1 != 0).then(|| self.state.x[usize::from(insn.rs1)]);
                let asid = (insn.rs2 != 0).then(|| self.state.x[usize::from(insn.rs2)] as u16);
                self.stats.sfence(address.is_some(), asid.is_some());
                self.mmu.sfence(address, asid);
                self.state.pc = self.state.pc.wrapping_add(u64::from(insn.len));
                self.retire(1);
                Ok(())
            }
            other => unreachable!("not a system instruction of the loop: {other:?}"),
        }
    }

    /// A CSR instruction, as the model's `doCSR`.
    fn csr(&mut self, insn: &decode::Instruction, raw: u32) -> Result<(), Trap> {
        use Mnemonic::*;
        let number = insn.extra as u16;
        let immediate = matches!(insn.mnemonic, Csrrwi | Csrrsi | Csrrci);
        let (source, source_zero) = if immediate {
            (insn.imm as u64 & 0x1f, insn.imm & 0x1f == 0)
        } else {
            (self.state.x[usize::from(insn.rs1)], insn.rs1 == 0)
        };
        let swap = matches!(insn.mnemonic, Csrrw | Csrrwi);
        let reads = !swap || insn.rd != 0;
        let writes = swap || !source_zero;
        self.stats.csr(number, writes);
        if !csr::accessible(&self.state, number, self.state.privilege, writes) {
            if csr::lookup(number).is_none() {
                self.unknown.insert(Unknown::Csr {
                    number,
                    write: writes,
                });
            }
            return Err(Trap::illegal(raw));
        }
        // `minstret` counts this instruction under the inhibit of the start
        // of the step, `mcycle` under the one after it.
        let count_instret = self.state.csr.mcountinhibit & 4 == 0;
        let time = self.lines.time();
        let lines = self.lines.pending();
        let read = if reads {
            csr::read(&self.state, number, time)
        } else {
            0
        };
        let dest = match number {
            number::MIP => csr::mip_with_platform(&self.state, lines),
            number::SIP => csr::mip_with_platform(&self.state, lines) & self.state.csr.mideleg,
            _ => read,
        };
        let mut written = csr::Written::default();
        if writes {
            let value = match insn.mnemonic {
                Csrrw | Csrrwi => source,
                Csrrs | Csrrsi => read | source,
                _ => read & !source,
            };
            written = csr::write(&mut self.state, number, value);
            if written.pmp {
                self.mmu.pmp_changed();
            }
        }
        if insn.rd != 0 {
            self.state.x[usize::from(insn.rd)] = dest;
        }
        self.state.pc = self.state.pc.wrapping_add(u64::from(insn.len));
        self.tick();
        self.executed = self.executed.wrapping_add(1);
        if count_instret && !written.minstret {
            self.state.instret = self.state.instret.wrapping_add(1);
        }
        Ok(())
    }

    /// Fetch the instruction at the virtual `pc`, whose first two bytes are
    /// at the physical `physical`: its bits and its decoding, and whether
    /// it crosses into the next page. The second half of an instruction
    /// that crosses a page is translated for its own page (R6).
    fn fetch(&mut self, pc: u64, physical: u64) -> Result<(u32, decode::Instruction, bool), Trap> {
        let mut low = [0u8; 2];
        self.memory
            .read(physical, &mut low)
            .map_err(|_| mmu::access_fault(Kind::Fetch, pc))?;
        let low = u16::from_le_bytes(low);
        if low & 3 != 3 {
            return Ok((u32::from(low), decode::decode(low, 0), false));
        }
        let second = pc.wrapping_add(2);
        let crosses = second.is_multiple_of(PAGE);
        // The model fetches 4 bytes at a PC aligned to 4 and two halves
        // otherwise, each translated and checked by PMP (`fetch.sail`).
        let high_address = if pc % 4 == 2 {
            self.mmu
                .translate(
                    &mut self.memory,
                    &self.state,
                    second,
                    2,
                    Kind::Fetch,
                    self.state.privilege,
                )?
                .address
        } else {
            physical + 2
        };
        let mut high = [0u8; 2];
        self.memory
            .read(high_address, &mut high)
            .map_err(|_| mmu::access_fault(Kind::Fetch, second))?;
        let high = u16::from_le_bytes(high);
        Ok((
            u32::from(low) | (u32::from(high) << 16),
            decode::decode(low, high),
            crosses,
        ))
    }

    /// Translate the block at the virtual `entry`, which is at the physical
    /// `physical`. A block holds one page of code; an instruction that
    /// crosses a page is alone in its block (R6).
    fn translate(
        &mut self,
        entry: u64,
        physical: u64,
        limit: u32,
        context: u32,
    ) -> Result<Translated, Trap> {
        self.translations += 1;
        // The protocol of the code watch (`Memory::watch_code`): the page
        // says that it holds code before the stamp is taken, and the stamp
        // before the code is read. Without the watch a memory that lets a
        // CPU write a page without code straight (`GuestBus`) moves no
        // stamp for a store into code that this hart translated, and the
        // block stays valid over the new bytes.
        let watch = self.memory.watch_code(physical);
        let stamp = self.memory.code_stamp(physical, 1);
        // The lifter fills the block of the translation before, which the
        // translator keeps (phase 3c C6).
        let mut builder = Builder::with_block(
            std::mem::take(&mut self.translator.block),
            std::mem::take(&mut self.translator.spare),
            entry,
        );
        builder.privilege = self.state.privilege;
        if jit::context_reads_time(context) {
            builder.time = Some(self.lines.clock_address());
        }
        let mut fence = false;
        let page = entry / PAGE;
        let mut end = entry;
        let mut keep = true;
        let mut first = None;
        while !builder.ended {
            let pc = builder.pc;
            if builder.completed == limit || (builder.completed > 0 && pc / PAGE != page) {
                builder.leave(pc);
                break;
            }
            let (raw, insn, crosses) = match self.fetch(pc, physical + (pc - entry)) {
                Ok(fetched) => fetched,
                Err(trap) if builder.completed == 0 => {
                    let (block, spare) = builder.finish();
                    self.translator.recycle(block, spare);
                    return Err(trap);
                }
                Err(_) => {
                    builder.leave(pc);
                    break;
                }
            };
            if crosses && builder.completed > 0 {
                builder.leave(pc);
                break;
            }
            first.get_or_insert(raw);
            fence = insn.mnemonic == Mnemonic::FenceI;
            end = end.max(pc + u64::from(insn.len).min(PAGE - pc % PAGE));
            keep &= !crosses;
            lift::lift(&mut builder, &insn, raw);
            if !builder.ended {
                builder.completed += 1;
                builder.pc = pc.wrapping_add(u64::from(insn.len));
                if crosses {
                    builder.leave(builder.pc);
                }
            }
        }
        let (mut block, spare) = builder.finish();
        dce::prune_scalars_with(&mut block, &mut self.translator.prune);
        let len = end.wrapping_sub(entry).max(2);
        let start = physical;
        // A block is kept inside the page of its entry. A write that ended
        // the watch while the code was read leaves the block without a
        // stamp: it runs once.
        let same_page = self
            .memory
            .code_stamp(start, len as usize)
            .map(|now| (now.first_page, now.last_page))
            == stamp.map(|then| (then.first_page, then.last_page));
        let held = watch.is_none_or(|word| self.memory.watch_holds(physical, word));
        let mut translated = lower(
            &block,
            &mut self.translator,
            start,
            len,
            stamp.filter(|_| held && same_page),
            keep,
        );
        self.translator.recycle(block, spare);
        translated.first = first.unwrap_or(0);
        translated.fence = fence;
        translated.watched = held;
        translated.bytes = translated.measure();
        if let (Some(forms), true) = (&mut self.forms, watch.is_some()) {
            forms.code_page(physical);
        }
        Ok(translated)
    }
}

/// Run the operations of `block` on `frame` from the registers of `state`,
/// as the interpreter of the block form: the index of the exit that it
/// leaves through, with the exception of a refused access in `pending`.
fn interpret<M: Memory>(
    block: &Translated,
    frame: &mut Vec<u64>,
    state: &State,
    memory: &mut M,
    mmu: &mut Mmu,
    reservation: &mut Option<Reservation>,
    pending: &mut Option<Trap>,
) -> usize {
    frame.clear();
    frame.extend_from_slice(&block.frame);
    for (place, register) in &block.inputs {
        place.write(frame, u128::from(state.slot(usize::from(*register))));
    }
    for op in &block.ops {
        if (op.code as u8) < FIRST_EFFECT {
            // SAFETY: `translate` checked every word and generic index that
            // the operation names against this frame.
            let done = unsafe { block::step_unchecked(op, frame, &block.generics) };
            assert!(
                done,
                "an operation of the block outside its domain at {:#x}",
                state.pc
            );
            continue;
        }
        match op.code {
            Code::Guard => {
                if (frame[usize::from(op.a)] != 0) != (op.aux == 1) {
                    return op.imm as usize;
                }
                continue;
            }
            Code::Call => {
                let call = &block.calls[op.imm as usize];
                if let Err(trap) = call.effect(frame, memory, mmu, reservation, state) {
                    let Callee::Atomic { exit, .. } = call.callee else {
                        unreachable!("only an instruction of A refuses its access");
                    };
                    *pending = Some(trap);
                    return exit;
                }
                continue;
            }
            _ => {}
        }
        if let Err(trap) = access(op, frame, memory, mmu, reservation, state) {
            *pending = Some(trap);
            return op.imm as usize;
        }
    }
    block.last
}

/// The bytes of a load or a store of a block.
fn access_bytes(code: Code) -> usize {
    match code {
        Code::Load1 | Code::Store1 => 1,
        Code::Load2 | Code::Store2 => 2,
        Code::Load4 | Code::Store4 => 4,
        Code::Load8 | Code::Store8 => 8,
        other => unreachable!("not an access of this core: {other:?}"),
    }
}

/// Whether the operation is a load.
fn is_load(code: Code) -> bool {
    matches!(code, Code::Load1 | Code::Load2 | Code::Load4 | Code::Load8)
}

/// Run the load or the store `op` of a block on `frame`: the interpreter
/// and the thunk of compiled code make every access through here.
fn access<M: Memory>(
    op: &Op,
    frame: &mut [u64],
    memory: &mut M,
    mmu: &mut Mmu,
    reservation: &mut Option<Reservation>,
    state: &State,
) -> Result<(), Trap> {
    let address = frame[usize::from(op.a)];
    let bytes = access_bytes(op.code);
    if is_load(op.code) {
        frame[usize::from(op.dst)] = load(memory, mmu, state, address, bytes)?;
        Ok(())
    } else {
        let value = frame[usize::from(op.b)].to_le_bytes();
        store_data(memory, mmu, reservation, state, address, &value[..bytes])
    }
}

/// A load of `bytes` bytes at the virtual `vaddr` from a block, with the
/// translation and the checks of the model: two accesses when it crosses a
/// page under translation, each translated for its page.
fn load<M: Memory>(
    memory: &mut M,
    mmu: &mut Mmu,
    state: &State,
    vaddr: u64,
    bytes: usize,
) -> Result<u64, Trap> {
    let privilege = mmu::data_privilege(state);
    let in_page = (PAGE - vaddr % PAGE) as usize;
    let parts: &[(u64, usize)] = if mmu::levels(&state.csr, privilege) > 0 && in_page < bytes {
        &[
            (vaddr, in_page),
            (vaddr.wrapping_add(in_page as u64), bytes - in_page),
        ]
    } else {
        &[(vaddr, bytes)]
    };
    let mut buffer = [0u8; 8];
    let mut offset = 0;
    for &(address, len) in parts {
        let translated =
            mmu.translate(memory, state, address, len as u64, Kind::Load, privilege)?;
        memory
            .read(translated.address, &mut buffer[offset..offset + len])
            .map_err(|_| mmu::access_fault(Kind::Load, address))?;
        offset += len;
    }
    Ok(u64::from_le_bytes(buffer))
}

/// A store of `value` at the virtual `vaddr` from a block, as `load` and
/// the model's `vmem_write_addr`: the part in the first page is written
/// before the second is translated.
fn store_data<M: Memory>(
    memory: &mut M,
    mmu: &mut Mmu,
    reservation: &mut Option<Reservation>,
    state: &State,
    vaddr: u64,
    value: &[u8],
) -> Result<(), Trap> {
    let privilege = mmu::data_privilege(state);
    let bytes = value.len();
    let in_page = (PAGE - vaddr % PAGE) as usize;
    let parts: &[(u64, usize)] = if mmu::levels(&state.csr, privilege) > 0 && in_page < bytes {
        &[
            (vaddr, in_page),
            (vaddr.wrapping_add(in_page as u64), bytes - in_page),
        ]
    } else {
        &[(vaddr, bytes)]
    };
    let mut offset = 0;
    for &(address, len) in parts {
        let translated =
            mmu.translate(memory, state, address, len as u64, Kind::Store, privilege)?;
        let part = &value[offset..offset + len];
        if !own_write(memory, reservation, |memory| {
            store(memory, translated.address, part)
        }) {
            return Err(mmu::access_fault(Kind::Store, address));
        }
        offset += len;
    }
    Ok(())
}

/// A 32-bit value sign-extended to 64, or a 64-bit one as it is.
fn extend(value: u64, len: usize) -> u64 {
    if len == 4 {
        value as u32 as i32 as i64 as u64
    } else {
        value
    }
}

/// Run the instruction of A `m` with the address `vaddr` and the operand
/// `source` (phase 3c C2, H1a: an effect of its block, `Callee::Atomic`):
/// the value of `rd`, or the exception that it raises.
///
/// The order of the model: for `lr` and `sc` the alignment first (a
/// misaligned one is an access fault, `misaligned.lrsc`), then the
/// translation and PMP; for an AMO the translation, then the alignment
/// (the `amo` of the RAM region of `rv64-3b.json`); then the access. An
/// `sc` that does not match the reservation writes nothing and gives 1, and
/// every `sc` that retires ends the reservation.
fn atomic<M: Memory>(
    memory: &mut M,
    mmu: &mut Mmu,
    state: &State,
    reservation: &mut Option<Reservation>,
    m: Mnemonic,
    vaddr: u64,
    source: u64,
) -> Result<u64, Trap> {
    use Mnemonic::*;
    let len = usize::from(lift::atomic::bytes(m));
    let kind = match m {
        LrW | LrD => Kind::Load,
        ScW | ScD => Kind::Store,
        _ => Kind::Amo,
    };
    // A misaligned `lr` or `sc` faults before its translation
    // (`misaligned.lrsc`); a misaligned AMO is translated first, and then
    // the RAM region refuses it (its `amo` of `misaligned_exceptions`).
    let misaligned = !vaddr.is_multiple_of(len as u64);
    if misaligned && kind != Kind::Amo {
        return Err(mmu::access_fault(kind, vaddr));
    }
    let privilege = mmu::data_privilege(state);
    let address = mmu
        .translate(memory, state, vaddr, len as u64, kind, privilege)?
        .address;
    if misaligned {
        return Err(mmu::access_fault(kind, vaddr));
    }
    let fault = mmu::access_fault(kind, vaddr);
    Ok(match m {
        LrW | LrD => {
            let mut buffer = [0u8; 8];
            let generation = memory
                .load_reserved(address, &mut buffer[..len])
                .map_err(|_| fault)?;
            *reservation = Some(Reservation {
                address,
                len,
                generation,
                value: buffer,
            });
            extend(u64::from_le_bytes(buffer), len)
        }
        ScW | ScD => {
            let bytes = source.to_le_bytes();
            let held = reservation.filter(|held| held.set() == address & !(RESERVATION_SET - 1));
            let stored = match held {
                // Without a reservation the model still checks the access
                // (`phys_access_check`): memory that is not RAM reserves
                // nothing, and the `sc` faults.
                None => {
                    let ram = memory.ram_bounds(address).is_some_and(|(low, high)| {
                        low <= address && address + len as u64 - 1 <= high
                    });
                    if !ram {
                        return Err(fault);
                    }
                    false
                }
                // The `sc` of its own `lr`: no stamped write reached the
                // granules, and then one compare and exchange of the host
                // against the value of the `lr`. Another hart writes RAM
                // straight and moves no stamp (card S3), so the exchange is
                // what fails the `sc` after its store (C10); one that wrote
                // the same value back is taken as made before the `lr`, as
                // for aarch64 (card #1232).
                Some(held) if held.address == address && held.len == len => {
                    memory_intact(memory, &held)
                        && memory
                            .compare_and_store(address, &held.value[..len], &bytes[..len])
                            .map_err(|_| fault)?
                }
                Some(held) => memory
                    .store_conditional(address, &bytes[..len], held.generation)
                    .map_err(|_| fault)?,
            };
            *reservation = None;
            u64::from(!stored)
        }
        m => {
            let old = own_write(memory, reservation, |memory| {
                amo(memory, m, address, source, len)
            })
            .ok_or(fault)?;
            extend(old, len)
        }
    })
}

/// The AMO `m` of `len` bytes at `address` with the operand `source`: the
/// old value, zero-extended, after the new one is in memory. One
/// compare-and-store against the writes of every other hart, again until
/// no write came between the read and it. `None` when the memory refuses
/// the access.
fn amo<M: Memory>(
    memory: &mut M,
    m: Mnemonic,
    address: u64,
    source: u64,
    len: usize,
) -> Option<u64> {
    use Mnemonic::*;
    let mask = if len == 4 { 0xffff_ffff } else { u64::MAX };
    let signed = |value: u64| extend(value, len) as i64;
    loop {
        let mut buffer = [0u8; 8];
        memory.read(address, &mut buffer[..len]).ok()?;
        let old = u64::from_le_bytes(buffer);
        let operand = source & mask;
        let new = match m {
            AmoswapW | AmoswapD => operand,
            AmoaddW | AmoaddD => old.wrapping_add(operand),
            AmoxorW | AmoxorD => old ^ operand,
            AmoandW | AmoandD => old & operand,
            AmoorW | AmoorD => old | operand,
            AmominW | AmominD => {
                if signed(old) <= signed(operand) {
                    old
                } else {
                    operand
                }
            }
            AmomaxW | AmomaxD => {
                if signed(old) >= signed(operand) {
                    old
                } else {
                    operand
                }
            }
            AmominuW | AmominuD => old.min(operand),
            AmomaxuW | AmomaxuD => old.max(operand),
            other => unreachable!("not an AMO: {other:?}"),
        } & mask;
        let new = new.to_le_bytes();
        if memory
            .compare_and_store(address, &buffer[..len], &new[..len])
            .ok()?
        {
            return Some(old);
        }
    }
}

/// Make a write of this hart through `write`, keeping its reservation: the
/// model's hart does not lose its reservation to its own store
/// (`invalidate_on_same_hart_store` false), but the write moves the
/// generation of its granules. A reservation that was intact before the
/// write takes the new generation, under the memory's transaction lock, so
/// that no write of another hart lands between the check and the new
/// generation and is taken for this hart's own.
fn own_write<M: Memory, T>(
    memory: &mut M,
    reservation: &mut Option<Reservation>,
    write: impl FnOnce(&mut M) -> T,
) -> T {
    let Some(held) = *reservation else {
        return write(memory);
    };
    let lock = memory.transaction_lock();
    let _atomic = lock.as_ref().map(|lock| lock.lock());
    let intact = memory_intact(memory, &held);
    let result = write(memory);
    if intact {
        let mut value = held.value;
        if memory.read(held.address, &mut value[..held.len]).is_err() {
            value = held.value;
        }
        *reservation = Some(Reservation {
            generation: memory.reservation_generation(held.address, held.len),
            value,
            ..held
        });
    }
    result
}

/// Whether no stamped write reached the granules of `held` since its `lr`.
fn memory_intact<M: Memory>(memory: &M, held: &Reservation) -> bool {
    memory.reservation_generation(held.address, held.len) == held.generation
}

/// Store `value` at `address` as the Sail model does: an aligned store, or a
/// misaligned one inside one granule, is one write. A misaligned store that
/// crosses a granule is made of aligned pieces of the size that the address
/// is aligned to, in increasing order (`order_decreasing` false), each its
/// own physical write (`mmu::pieces`). `false` when the memory refuses a
/// piece.
fn store<M: Memory>(memory: &mut M, address: u64, value: &[u8]) -> bool {
    let (count, piece) = mmu::pieces(address, value.len() as u64);
    if count == 1 {
        return memory.write(address, value).is_ok();
    }
    value
        .chunks(piece as usize)
        .enumerate()
        .all(|(i, part)| memory.write(address + i as u64 * piece, part).is_ok())
}

/// Lower `block`, which the lifter made, into the block form, with the
/// buffers of `translator` (phase 3c C6). The block takes lists of its own
/// size, and the buffers keep theirs.
fn lower(
    block: &vmlab_hv_tcg_ir::native::block::BlockOf<lift::RvExit>,
    translator: &mut Translator,
    start: u64,
    len: u64,
    stamp: Option<CodeStamp>,
    keep: bool,
) -> Translated {
    let graph = &block.graph;
    let Translator {
        lowering,
        seen,
        roots,
        scheduled,
        inputs,
        calls,
        exits,
        writes,
        ..
    } = translator;
    lowering.reset(graph).expect("a block of C1 fits the frame");
    seen.clear();
    seen.resize(graph.scalars.len(), false);
    inputs.clear();
    calls.clear();
    let mut last = None;
    let mut atomic = false;
    for event in &block.events {
        roots.clear();
        match event {
            Event::Guard {
                condition, exit, ..
            } => {
                roots.push(*condition);
                exit_roots(&block.exits[*exit], roots);
            }
            Event::ReadMemory { address, error, .. } => {
                roots.push(*address);
                exit_roots(&block.exits[*error], roots);
            }
            Event::WriteMemory {
                address,
                value,
                error,
                ..
            } => {
                roots.extend([*address, *value]);
                exit_roots(&block.exits[*error], roots);
            }
            Event::AtomicMemory {
                address,
                operands,
                error,
                ..
            } => {
                roots.extend([*address, operands[0]]);
                exit_roots(&block.exits[*error], roots);
            }
            Event::Call { args, .. } => roots.extend(args.iter().copied()),
            Event::Exit(exit) => exit_roots(&block.exits[*exit], roots),
            other => unreachable!("an event that the lifters do not make: {other:?}"),
        }
        emit(graph, lowering, seen, scheduled, inputs, calls, roots);
        match event {
            Event::Guard {
                condition,
                expected,
                exit,
            } => {
                let a = lowering.word(*condition);
                lowering.effect(Code::Guard, u8::from(*expected), 0, a, 0, *exit as u64);
            }
            Event::ReadMemory {
                address,
                bytes,
                result,
                error,
                ..
            } => {
                let code = match bytes {
                    1 => Code::Load1,
                    2 => Code::Load2,
                    4 => Code::Load4,
                    _ => Code::Load8,
                };
                let (dst, a) = (lowering.word(*result), lowering.word(*address));
                lowering.effect(code, 0, dst, a, 0, *error as u64);
            }
            Event::WriteMemory {
                address,
                value,
                bytes,
                error,
                ..
            } => {
                let code = match bytes {
                    1 => Code::Store1,
                    2 => Code::Store2,
                    4 => Code::Store4,
                    _ => Code::Store8,
                };
                let (a, b) = (lowering.word(*address), lowering.word(*value));
                lowering.effect(code, 0, 0, a, b, *error as u64);
            }
            Event::AtomicMemory {
                address,
                operands,
                op,
                result,
                error,
                ..
            } => {
                atomic = true;
                lowering.effect(Code::Call, 0, 0, 0, 0, calls.len() as u64);
                calls.push(Call::new(
                    Callee::Atomic {
                        mnemonic: lift::atomic::MNEMONICS[usize::from(*op)],
                        exit: *error,
                    },
                    &[lowering.place(*address), lowering.place(operands[0])],
                    Some(lowering.place(*result)),
                    u128::from(u64::MAX),
                ));
            }
            Event::Call {
                helper,
                args,
                results,
            } => {
                let callee = if std::ptr::eq(helper.0, &crate::helpers::FENCE) {
                    Callee::Fence
                } else if std::ptr::eq(helper.0, &crate::helpers::CSR_READ) {
                    let number = graph
                        .literal(args[0])
                        .expect("the number of a CSR read is a constant");
                    Callee::Csr(number as u16)
                } else {
                    unreachable!("an ordered helper that the lifters do not call");
                };
                lowering.effect(Code::Call, 0, 0, 0, 0, calls.len() as u64);
                calls.push(Call::new(
                    callee,
                    &[],
                    results.first().map(|result| lowering.place(*result)),
                    u128::from(u64::MAX),
                ));
            }
            Event::Exit(exit) => {
                last = Some(*exit);
                break;
            }
            _ => unreachable!(),
        }
    }
    exits.clear();
    writes.clear();
    for exit in &block.exits {
        let first = writes.len() as u32;
        writes.extend(
            exit.writeback
                .writes
                .iter()
                .map(|(slot, scalar)| (*slot as u8, lowering.place(*scalar))),
        );
        exits.push(LoweredExit {
            writes: (first, writes.len() as u32),
            next: match &exit.next {
                Next::Pc(scalar) => LoweredNext::Pc(lowering.place(*scalar)),
                Next::Relative(scalar) => LoweredNext::Relative(lowering.place(*scalar)),
                Next::Stop { distance, stop, .. } => LoweredNext::Stop {
                    distance: *distance,
                    stop: *stop,
                },
            },
            completed: exit.completed,
        });
    }
    let words = lowering.frame.len();
    let generics = lowering.generics.len();
    let in_frame = |place: Place| usize::from(place.slot) + usize::from(place.wide) < words;
    for op in &lowering.ops {
        assert!(
            block::op_in_frame(op, words, generics),
            "an operation outside its frame"
        );
        if op.code == Code::Generic {
            let generic = &lowering.generics[op.imm as usize];
            assert!(generic.args().into_iter().all(in_frame) && in_frame(generic.dst()));
        }
    }
    let in_frame_call =
        |call: &Call| call.args().iter().copied().all(in_frame) && call.result.is_none_or(in_frame);
    assert!(
        calls.iter().all(in_frame_call),
        "a helper call outside its frame"
    );
    Translated {
        frame: lowering.frame.clone(),
        ops: lowering.ops.clone(),
        generics: lowering.generics.clone(),
        calls: calls.clone(),
        inputs: inputs.clone(),
        exits: exits.clone(),
        writes: writes.clone(),
        last: last.expect("a block ends with an exit"),
        start,
        len,
        stamp,
        first: 0,
        keep,
        fence: false,
        watched: false,
        compiled: None,
        checked: std::cell::Cell::new(None),
        atomic,
        runs: std::cell::Cell::new(0),
        seen: std::cell::Cell::new(0),
        bytes: 0,
    }
}

fn exit_roots(exit: &lift::RvExit, roots: &mut Vec<ScalarId>) {
    roots.extend(exit.writeback.writes.iter().map(|(_, scalar)| *scalar));
    match &exit.next {
        Next::Pc(scalar) | Next::Relative(scalar) => roots.push(*scalar),
        Next::Stop { .. } => {}
    }
}

fn emit(
    graph: &Graph,
    lowering: &mut Lowering,
    seen: &mut [bool],
    scheduled: &mut Vec<ScalarId>,
    inputs: &mut Vec<(Place, u8)>,
    calls: &mut Vec<Call>,
    roots: &[ScalarId],
) {
    scheduled.clear();
    schedule::scalars_into(graph, roots, seen, scheduled);
    for &id in scheduled.iter() {
        match &graph.scalars[id].operation {
            Operation::Constant(value) => lowering.constant(id, *value),
            Operation::Input(register) => inputs.push((lowering.place(id), *register as u8)),
            Operation::Effect(_) => {}
            // A pure helper runs at its place among the operations.
            Operation::Call { helper, args } => {
                let HelperFn::Pure(function) = helper.0.function else {
                    unreachable!("the lifters call pure helpers only");
                };
                let mask = match graph.scalars[id].ty {
                    ScalarType::Bits(width) if width < 128 => (1u128 << width) - 1,
                    ScalarType::Bool => 1,
                    _ => u128::MAX,
                };
                lowering.effect(Code::Call, 0, 0, 0, 0, calls.len() as u64);
                assert!(
                    args.len() <= CALL_ARGUMENTS,
                    "a helper with too many arguments"
                );
                let mut places = [Place::default(); CALL_ARGUMENTS];
                for (place, arg) in places.iter_mut().zip(args) {
                    *place = lowering.place(*arg);
                }
                calls.push(Call::new(
                    Callee::Pure(function),
                    &places[..args.len()],
                    Some(lowering.place(id)),
                    mask,
                ));
            }
            _ => lowering.scalar(graph, id),
        }
    }
}
