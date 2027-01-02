//! The interpreter loop: translate a block at the PC, run it on the slot
//! executor of `vmlab-hv-tcg-ir`, write the registers back, repeat.
//!
//! The addresses of a guest are virtual. Every fetch, load and store goes
//! through the softmmu TLB of the CPU (`mmu.rs`, DESIGN.md R12) to a
//! physical address on a `Memory`, also while the MMU of the guest is off.
//! The loop takes the exceptions and the interrupts of the guest itself
//! (`exception.rs`), among them the data and instruction aborts, and runs
//! the system instructions that end a block (`Trap`). It stops for what
//! only its owner can serve: a hypercall, a `WFI` with no interrupt line
//! high, the end of a budget, and an instruction that has no lifter yet.
//!
//! A block is lowered once into its pre-decoded form (`block`, the gate of
//! card C5) and kept under its PC. That form is pure scalar code with memory
//! events between it: loads, stores and guards, in the order of the
//! instructions. Each event names an exit
//! that holds the registers as they were before its instruction, so a failed
//! access leaves the registers of that instruction untouched. What such an
//! exit writes back is computed by operations of its own, which run only
//! when the block leaves there (card S4).
//!
//! A block lifted for a context without `Context::strict` (the MMU on and
//! SCTLR_EL1.A clear) checks no alignment before a load or a store. The
//! access asks for the alignment of Device memory itself, on the slow path
//! that a page of Device memory takes, and takes that fault where the
//! alignment guard of a strict block takes it (`device_faults`).
//!
//! The exclusive monitor of a CPU is the address of its last exclusive
//! load, the value that the load read, and the write generation of the
//! memory's reservation granules at that moment (`Memory::load_reserved`).
//! What it does on one CPU follows what the lockstep saw QEMU do (S6,
//! DESIGN.md U1): an exclusive store writes when its address is the marked
//! one and the memory, read at the size of the store, still holds the value.
//! The sizes of the load and of the store need not be the same, which the
//! architecture leaves open. A store that finds another address, or no
//! mark, reads no memory and fails. Every exclusive store that completes
//! ends the mark. A store of this CPU between the two keeps the mark, and
//! an exception keeps it. An exception return and `CLREX` end it.
//!
//! The store also asks that no stamped write reached the granules of the
//! load (`Memory::reservation_generation`): a device write, or a write into
//! a page of translated code, fails it also when it left the value as it
//! was. It writes with one compare and exchange against the value of the
//! load (`Memory::compare_and_store`), because another CPU writes a page
//! without code straight and moves no stamp (card S3): a write of another
//! CPU that changed the value fails the store, and one that wrote the same
//! value back does not, as on QEMU.
//!
//! No lock of the machine is taken by an exclusive load, an exclusive store,
//! or a store while a mark is set (card #1232). The check of the generation
//! and the exchange are two steps, so a stamped write of another CPU that
//! leaves the value as it was can land between them, and the store then
//! succeeds. This is the ABA case: the architecture fails such a store,
//! vmlab-hv does not, and the operator accepted the difference (3e
//! DESIGN.md, "Exclusives without the lock").
//!
//! A load or a store whose page the TLB holds with its host address
//! (`Memory::host_page`) reads and writes the host mapping itself. A store
//! does so only while no CPU holds code of the page, which its watch word
//! says, and it moves no stamp then.
//!
//! With the JIT on, those same two paths fill the fast TLB of compiled code
//! (3e DESIGN.md H7, `Side::fill_fast`), whose inlined loads and stores of
//! 1 to 8 bytes reach the host mapping without a call. What H7a asks of an
//! entry is what the paths above ask of their own hits: a read entry for a
//! page of RAM with the read permission of the level, a write entry also
//! for a page with a watch word that is even, which no translated code of
//! this CPU is in (H11a). An exclusive mark of this CPU changes nothing
//! here (card #2916): a straight store moves no stamp, so there is nothing
//! to carry over it, and the exclusive store compares the value. An
//! inlined access hits wherever its bytes are in the page of the entry,
//! aligned or not (N10, card T3-D1). So while blocks are lifted without
//! `Context::strict`, a page of Device memory gets no entry: only the
//! paths above check the alignment that it asks (card S4). With the MMU
//! off or SCTLR_EL1.A set, the guards of a strict block check at least
//! that before every access. An unprivileged access (`LDTR`, `STTR`) is made
//! as EL0 at either level, so it fills and hits the tables of EL0 (card
//! #1221). An exclusive access and one of 16 bytes into one register
//! (`Access16`) never fill and never hit. A store through the fast TLB reads the watch word after its
//! write and tells the memory when it is odd, as a store of the path above
//! does. The dirty marking of the memory (H7e) is the stamps of card S3:
//! a write that skips it is one that the path above makes straight too.
//!
//! A block is kept under its virtual PC, its context and the physical
//! address of its code, so a new mapping of the same PC finds no old block.
//! It also keeps the code stamp of the memory for its bytes
//! (`Memory::code_stamp`). A store of this CPU into a page that holds
//! translated code, and a write of anything else to the memory, start a new
//! epoch: a block of an older epoch is used again only when its stamp still
//! holds. A write of another CPU is seen at the start of `run` and `step`
//! and at every exception and exception return, which are the points where
//! the architecture lets a CPU see new code.
//!
//! A memory that names the pages whose code a write ended
//! (`Memory::code_ended_since`) needs no new epoch for them (macos-m1 card
//! #3131): the CPU takes the blocks of those pages out of its caches, by a
//! list of the blocks of each page (`Cache::pages`), and cuts the links to
//! them alone (`Cpu::end_pages`). There the watch word of a page says whether
//! a store hits code, that of any CPU, and a block without a stamp runs once
//! and never goes into a cache. `VMLAB_HV_JIT_PAGES=0` gives the epochs back.
//!
//! Sources read: S6 for what a system instruction does at each level (the
//! lockstep of the cards C6 and C8 and the probe of the system registers).
//! This file holds no other instruction semantics.

mod record;
mod shared;

use self::record::{BlockBox, Body, Compiled, Numbers, Source, flag};
use self::shared::{Member, Next};
pub use self::shared::{SharedCode, SharedCounts};
use crate::asked::{Asked, What};
use crate::exception::{self, Cause, Exception};
use crate::generated::decode::{Record, decode_for};
use crate::lift::{A64Exit, A64Next, Builder, ExceptionClass, Lifted, PstateField, Trap, lift};
use crate::mmu::{self, JumpDrop, Kind, Miss, Mmu, Regime};
use crate::shootdown::Invalidation;
use crate::state::{Context, State, slot};
use crate::stored;
use crate::sysreg::{self, Denied, Environment, Extensions, reg, sctlr};
use crate::timer::{self, Clock};
use crate::track;
use crate::wait::Wait;
use std::sync::atomic::{AtomicU32, Ordering, compiler_fence};
use vmlab_hv_tcg::run::{self, Exit, Pending};
use vmlab_hv_tcg::{CodeStamp, Error, Memory};
use vmlab_hv_tcg_ir::block::{self, Code, FIRST_EFFECT, Generic, Lowering, Op, Place, Slot};
use vmlab_hv_tcg_ir::native::block::{BlockOf, Event};
use vmlab_hv_tcg_ir::native::fasthash::{FastMap, FastSet, SplitIter, SplitMap};
use vmlab_hv_tcg_ir::native::{
    Graph, Helper, HelperFn, Operation, ScalarId, ScalarType, dce, mask, schedule,
};
use vmlab_hv_tcg_jit as jit;
/// A defect that a test puts into the JIT (`Cpu::seed_jit_defect`).
pub use vmlab_hv_tcg_jit::{Defect as JitDefect, HOT_PARTS};

/// The most instructions in one block.
pub const BLOCK_INSTRUCTIONS: u32 = 64;

/// A machine CPU whose timer is armed reads the clock after this many
/// blocks, to leave its loop when the timer is due (`Cpu::run`).
const CLOCK_BLOCKS: u32 = 64;

/// The block cache is direct-mapped by the PC.
const CACHE_ENTRIES: usize = 1 << 16;
/// The heap bytes of the young generation of the store of a cache: the
/// blocks that a block of another PC took the entry of (`Cache`). The old
/// generation holds as much again at most.
const SPARE_BYTES: usize = 256 << 20;

/// The pages that hold translated code are a bit set over the low bits of
/// the page number. Two pages with the same low bits share a bit, which
/// costs a slower store and nothing else.
const CODE_PAGE_BITS: usize = 1 << 16;

/// How a guest calls what is above EL1 (DESIGN.md G4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Conduit {
    Hvc,
    Smc,
}

/// Why the loop stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stop {
    /// The instruction budget of `run` is used up.
    Budget,
    /// The record is decoded and has no lifter yet. The PC of the state is
    /// the instruction, and no part of it has changed the state.
    Unimplemented { pc: u64, record: Record },
    /// `HVC` or `SMC` at EL1, at the address `pc`. The PC of the state is
    /// the instruction after it. The machine serves the call (PSCI on
    /// `virt`) and runs on, or refuses it with `Cpu::refuse_hypercall`.
    Hypercall {
        conduit: Conduit,
        immediate: u16,
        pc: u64,
    },
    /// `WFI` with no interrupt line high. The PC of the state is the
    /// instruction after it. The machine waits for a line and runs on.
    Halt,
    /// `WFE` with the event register clear and no interrupt line high
    /// (card #1607). The PC of the state is the instruction after it. The
    /// machine waits, outside the run loop, for a line, an event of
    /// another CPU (`Shootdown::has_event`), or what `Cpu::take_event`
    /// finds, and runs on.
    WaitEvent,
    /// An error of the host, not of the guest.
    Host(String),
}

/// An exception or an interrupt that the CPU took.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Taken {
    pub cause: Cause,
    /// The instruction that took it, or that an interrupt came before.
    pub from: u64,
    /// The vector.
    pub to: u64,
}

/// What the guest asked for that this CPU does not have (DESIGN.md G3f). The
/// guest got the Undefined Instruction exception, as the architecture says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Unknown {
    /// A word that no selected record matches.
    Encoding(u32),
    /// `MRS` or `MSR` of a register without a row, or one that the CPU
    /// model leaves out.
    Register { encoding: u16, write: bool },
    /// `SYS` or `SYSL` of an operation that the CPU does not have, by
    /// op1:CRn:CRm:op2.
    Operation { encoding: u16, read: bool },
    /// A word in the range of AMX whose form no public text describes, on a
    /// CPU with AMX (`crate::amx`): its operation and its operand.
    Matrix { operation: u8, operand: u8 },
}

impl std::fmt::Display for Unknown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Encoding(word) => write!(f, "undefined instruction {word:08x}"),
            Self::Register { encoding, write } => write!(
                f,
                "{} of the system register {}, which this CPU does not have",
                if *write { "write" } else { "read" },
                sysreg::name(*encoding)
            ),
            Self::Operation { encoding, read } => write!(
                f,
                "{} of the system operation {}, which this CPU does not have",
                if *read { "SYSL" } else { "SYS" },
                operation_name(*encoding)
            ),
            Self::Matrix {
                operation: 17,
                operand,
            } => write!(
                f,
                "undefined matrix instruction (AMX operation 17, immediate {operand})"
            ),
            Self::Matrix { operation, .. } => write!(
                f,
                "undefined matrix instruction (AMX operation {operation})"
            ),
        }
    }
}

/// The name of a `SYS` operation for a log line: the names of the LLVM
/// tables, or the generic form.
pub fn operation_name(encoding: u16) -> String {
    use crate::generated::sysreg::{AT_OPS, DC_OPS, IC_OPS, TLBI_OPS};
    let named = |kind: &str, name: &str| format!("{kind} {name}");
    if let Some(op) = DC_OPS.iter().find(|op| op.encoding == encoding) {
        return named("DC", op.name);
    }
    if let Some(op) = AT_OPS.iter().find(|op| op.encoding == encoding) {
        return named("AT", op.name);
    }
    if let Some(op) = IC_OPS.iter().find(|op| op.encoding == encoding) {
        return named("IC", op.name);
    }
    let (op1, crn, crm, op2) = (
        encoding >> 11 & 7,
        encoding >> 7 & 15,
        encoding >> 3 & 15,
        encoding & 7,
    );
    if crn == 8
        && let Some(op) = TLBI_OPS.iter().find(|op| {
            u16::from(op.op1) == op1 && u16::from(op.crm) == crm && u16::from(op.op2) == op2
        })
    {
        return named("TLBI", op.name);
    }
    format!("S1_{op1}_C{crn}_C{crm}_{op2}")
}

/// The hook for a register without a row. `write`: the value of an `MSR`.
/// `Some`: the machine has the register, and the value is what an `MRS`
/// reads. A closure, so that it holds the device that answers and the
/// number of its CPU: the CPU interface of a GICv3 (phase-aarch64-v8x
/// DESIGN.md V3).
pub type RegisterHook =
    std::sync::Arc<dyn Fn(&mut State, u16, Option<u64>) -> Option<u64> + Send + Sync>;

/// The hook for a word that no selected record matches. `true`: the machine
/// ran it, and the CPU goes on at the next instruction.
pub type InstructionHook = fn(state: &mut State, word: u32) -> bool;

/// What a machine adds to the core (DESIGN.md G3e, A5): registers of the
/// IMPLEMENTATION DEFINED space and instructions of its own. Each hook is
/// asked before the Undefined Instruction exception is taken.
#[derive(Clone, Default)]
pub struct Hooks {
    pub register: Option<RegisterHook>,
    pub instruction: Option<InstructionHook>,
    /// The registers of `register` whose `MRS` the thunk of compiled code
    /// asks the hook for, and the run goes on (card #3123, G824). The thunk
    /// does not know the count of the instructions that ran: it gives the
    /// hook `state::UNCOUNTED` in `State::retired`. A hook that needs the
    /// count gives no answer then, changes nothing, and the loop asks again.
    pub thunk_reads: &'static [u16],
    /// The same for the `MSR` of a register of `register` (card #3784). The
    /// thunk looks at the interrupt lines again after it.
    pub thunk_writes: &'static [u16],
}

/// Why no block starts at the PC.
enum Refused {
    Stop(Stop),
    Exception(Exception),
    /// The PC has another physical address now, or its translation is of
    /// before a mail: the CPU looks again.
    Moved,
}

/// One access that the CPU made, for a harness that compares them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Access {
    pub address: u64,
    /// 1, 2, 4, 8 or 16.
    pub bytes: u8,
    /// The bytes, little-endian.
    pub value: u128,
    pub write: bool,
}

/// The mark that an exclusive load leaves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Reservation {
    /// The virtual address of the load, which a store is compared with.
    address: u64,
    /// The physical address, which the memory keeps the generation of.
    phys: u64,
    /// The size of the load.
    bytes: u8,
    generation: u64,
}

/// Why an access did not complete.
#[derive(Clone)]
enum Fault {
    /// A fault of the guest, with the address for FAR_EL1.
    Abort(mmu::Fault, u64),
    Host(String),
}

impl Fault {
    /// What a failed translation of `address` is.
    fn of(miss: Miss, address: u64) -> Self {
        match miss {
            Miss::Fault(fault) => Self::Abort(fault, address),
            Miss::Host(message) => Self::Host(message),
        }
    }

    /// What an error of the memory at the translation of `address` is: the
    /// memory holds nothing there, which is an external abort.
    fn memory(error: Error, address: u64) -> Self {
        match error {
            Error::Memory(_) => Self::Abort(mmu::Fault::EXTERNAL, address),
            other => Self::Host(other.to_string()),
        }
    }
}

/// Why a store did not complete.
enum Unstored {
    /// It goes into a page of translated code, in a block of more than one
    /// instruction.
    Retry,
    Fault(Fault),
    /// A fault that says "read": the alignment fault of an exclusive store,
    /// which QEMU reports that way (the lockstep of card C8).
    ReadFault(Fault),
}

impl From<Fault> for Unstored {
    fn from(fault: Fault) -> Self {
        Self::Fault(fault)
    }
}

/// Where the bytes of an access are: the physical address of the first, how
/// many of them the first page holds, and the physical address of the rest
/// when the access crosses into another page.
#[derive(Clone, Copy)]
struct Spot {
    first: u64,
    in_first: usize,
    second: u64,
}

/// The log of accesses, the outcomes of the exclusive stores and the
/// frame of the interpreter's run, which K3 keeps for a block.
#[derive(Default)]
struct CheckBuffers {
    log: Vec<Access>,
    outcomes: Vec<(bool, bool)>,
    frame: Vec<u64>,
}

/// What a block needs beside the registers and the memory.
struct Side {
    exclusive: Option<Reservation>,
    /// The value of the last exclusive load, with zeros above its size. A
    /// load of 16 bytes leaves its lower half here and its upper half in
    /// `exclusive_high`, which no other load changes.
    exclusive_value: u64,
    exclusive_high: u64,
    /// The accesses since the caller last took them, when it asked for them.
    log: Option<Vec<Access>>,
    /// While K3 checks a block (3e DESIGN.md): what each exclusive store of
    /// a block did, whether it wrote and whether it reports success, which
    /// the log of accesses alone does not say.
    outcomes: Option<Vec<(bool, bool)>>,
    /// The buffers that K3 uses again from block to block.
    check: CheckBuffers,
    /// A filter in front of `code_set`: a bit for the low bits of each
    /// physical page that holds translated code. A bit is clear again when
    /// no page of `code_set` has it (`code_counts`).
    code_pages: Vec<u64>,
    /// For each bit of `code_pages`, the pages of `code_set` that have it,
    /// up to `u8::MAX`, which stays.
    code_counts: Vec<u8>,
    /// The physical pages that hold translated code.
    code_set: FastSet<u64>,
    /// The memory names the pages whose code a write ended, and the CPU
    /// ends the blocks of those alone (macos-m1 card #3131).
    by_page: bool,
    /// With `by_page`, the addresses of the pages that a store of this CPU
    /// took out of `code_set` since the caches were last checked.
    own_pages: Vec<u64>,
    /// Writes of this CPU to the memory since the caches were last checked.
    own_writes: u64,
    /// One of them went into a page that holds translated code.
    code_written: bool,
    /// The translations of the CPU.
    mmu: Mmu,
    /// The block that runs is at EL0.
    user: bool,
    /// The mailboxes of the machine and the index of this CPU: a copy of
    /// `Cpu::shootdown`, which a store and a translation post to.
    shootdown: Option<(std::sync::Arc<crate::shootdown::Shootdown>, usize)>,
    /// The mails that can end what the CPU looked up before it took them: a
    /// translation, or a block and what its jump cache leads to.
    moved: u64,
    /// `Memory::ended_code` when this CPU last told the others.
    ended_code: u64,
    /// The store that the CPU shares with the others, and the block that it
    /// runs now, or null: while the CPU waits inside a block it keeps the
    /// part of that block and no other (macos-m1 card #3146, D4).
    store: Option<(std::sync::Arc<SharedCode>, usize)>,
    running: Running,
    /// Parts of the region were dropped during such a wait: the jump cache
    /// can lead into them, and is emptied before compiled code goes on.
    parts_gone: bool,
    /// The counts of `JitCounts::machine`.
    machine: MachineCounts,
    /// An alignment fault of an access that leaves its 4K page, from Device
    /// memory of stage 2 alone (`alignment_fault`): QEMU's `max` takes some
    /// of those as of stage 1 and some as of stage 2, and the lockstep
    /// `el2-s2` does not follow them (card Z20 of phase asahi).
    crossed_stage2_device: bool,
    /// The event register of `WFE` as this CPU sets it: `SEVL`, its own
    /// `SEV`, and a wake of its exclusive mark (card #1607). Another
    /// CPU's `SEV` sets the one of the mailbox.
    event: bool,
    /// The count of the system counter when the event register was last
    /// cleared: an event of the stream of the timer after it is pending.
    stream_seen: u64,
    /// The accesses of registers that ended their block, while the owner
    /// counts them (`Cpu::count_registers`).
    asked: Option<Box<Asked>>,
}

/// What a CPU of a machine of more than one did that the others see (3e
/// card J7): its exclusive loads and stores, the code mail and the pages of
/// new code that it told the others of, and the time that it waited for
/// them to take it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MachineCounts {
    pub exclusive_loads: u64,
    pub exclusive_stores: u64,
    /// The LSE atomics (phase-aarch64-v8x Y4) of the interpreter and of the
    /// thunk. Compiled code does not count those that it makes itself (card
    /// #3217).
    pub atomics: u64,
    pub code_mails: u64,
    pub code_pages: u64,
    pub wait_ns: u64,
    /// The broadcasts by kind and the wait of each (3e card T3-D4).
    pub waits: BroadcastWaits,
    /// The `TLBI` operations that this CPU applied, by kind.
    pub tlbi: TlbiCounts,
}

/// The `TLBI` operations that a CPU applied to its TLB, by what they name:
/// its own, and those that it took from the other CPUs (`mailed` of them).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TlbiCounts {
    pub all: u64,
    pub page: u64,
    pub range: u64,
    pub asid: u64,
    pub regime: u64,
    pub mailed: u64,
}

impl TlbiCounts {
    fn add(&mut self, invalidation: &Invalidation) {
        match invalidation {
            Invalidation::All => self.all += 1,
            Invalidation::Page { .. } => self.page += 1,
            Invalidation::Range { .. } => self.range += 1,
            Invalidation::Asid(..) => self.asid += 1,
            Invalidation::Regime(_) => self.regime += 1,
            Invalidation::CodePage(_) => {}
        }
    }

    /// Every one of them.
    pub fn total(&self) -> u64 {
        self.all + self.page + self.range + self.asid + self.regime
    }
}

/// The broadcasts of one CPU by kind (3e card T3-D4).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BroadcastWaits {
    /// `TLBI ... IS` of every entry, of one address, of one ASID.
    pub all: Waits,
    pub page: Waits,
    pub asid: Waits,
    /// A page that gets translated code (H11c).
    pub code_page: Waits,
    /// A store into translated code (H11a).
    pub code_mail: Waits,
}

/// How many broadcasts of one kind, how many of them found another CPU
/// to wait for, how many waited over `LONG_WAIT_NS`, and the time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Waits {
    pub count: u64,
    pub waited: u64,
    pub long: u64,
    pub ns: u64,
    pub max_ns: u64,
}

/// A wait for the other CPUs longer than this is counted apart: it is
/// more than a round trip of compiled code.
pub const LONG_WAIT_NS: u64 = 100_000;

impl Waits {
    fn add(&mut self, waited: bool, ns: u64) {
        self.count += 1;
        self.waited += u64::from(waited);
        self.long += u64::from(ns > LONG_WAIT_NS);
        self.ns += ns;
        self.max_ns = self.max_ns.max(ns);
    }
}

impl std::fmt::Display for Waits {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} ({} waited, {} long, {} us, longest {} us)",
            self.count,
            self.waited,
            self.long,
            self.ns / 1_000,
            self.max_ns / 1_000
        )
    }
}

/// `Side::running`.
struct Running(*const Compiled);

// SAFETY: the pointer names a block while its CPU runs it, and a CPU moves to
// another thread only between two runs.
unsafe impl Send for Running {}

/// The `Quiesce` of a device access of a block: the CPU is out of its run loop
/// (`Away`), and keeps the part of its block alone (`Side::keep_part`).
struct InDevice<'a> {
    away: crate::shootdown::Away<'a>,
    side: &'a Side,
}

impl vmlab_hv_tcg::Quiesce for InDevice<'_> {
    fn leave(&mut self) {
        self.side.keep_part();
        self.away.leave();
    }

    fn enter(&mut self) {
        self.away.enter();
    }
}

impl Side {
    /// What an exception return does beside the return itself: the
    /// exclusive mark of the CPU ends, and its event register is set
    /// (phase macos-m1, card #2836, S28). A kernel that waits for a lock
    /// word with a load exclusive and `WFE` can take an interrupt between
    /// the two. The mark that would have told it of a store of another
    /// CPU ends with the return, so without the event the `WFE` waited
    /// for a word that had changed already, until some interrupt. gem5
    /// (S2) sets its event register in the return too
    /// (`isa/insts/branch64.isa`).
    fn returned(&mut self) {
        self.exclusive = None;
        self.event = true;
    }

    fn new(state: &State) -> Self {
        Self {
            exclusive: None,
            exclusive_value: 0,
            exclusive_high: 0,
            log: None,
            outcomes: None,
            check: CheckBuffers::default(),
            code_pages: vec![0; CODE_PAGE_BITS / 64],
            code_counts: vec![0; CODE_PAGE_BITS],
            code_set: FastSet::default(),
            by_page: false,
            own_pages: Vec::new(),
            own_writes: 0,
            code_written: false,
            mmu: Mmu::new(state),
            user: false,
            shootdown: None,
            moved: 0,
            ended_code: 0,
            store: None,
            running: Running(std::ptr::null()),
            parts_gone: false,
            machine: MachineCounts::default(),
            crossed_stage2_device: false,
            event: false,
            stream_seen: 0,
            asked: None,
        }
    }

    /// Count `what`, when the owner asked for it.
    #[inline]
    fn count(&mut self, what: Option<What>, el: u8, by_loop: bool) {
        if let (Some(asked), Some(what)) = (&mut self.asked, what) {
            asked.add(what, el, by_loop);
        }
    }

    /// This CPU stored where another CPU can hold an exclusive mark: a CPU
    /// that waits in `WFE` with one looks at it again (card #1607).
    #[inline]
    fn nudge(&self) {
        if let Some((shootdown, id)) = &self.shootdown {
            shootdown.nudge(*id);
        }
    }

    fn invalidate(&mut self, invalidation: Invalidation) {
        self.machine.tlbi.add(&invalidation);
        match invalidation {
            Invalidation::All => self.mmu.flush(),
            Invalidation::Page {
                argument,
                asid,
                regime,
            } => self.mmu.flush_page(regime, argument, asid),
            Invalidation::Asid(asid, regime) => self.mmu.flush_asid(regime, asid),
            Invalidation::Range {
                argument,
                asid,
                regime,
            } => self.mmu.flush_range(regime, argument, asid),
            Invalidation::Regime(regime) => self.mmu.flush_regime(regime),
            Invalidation::CodePage(phys) => self.mmu.drop_writes(phys),
        }
    }

    /// Apply what the other CPUs posted. After code mail, as after a store
    /// of this CPU into its code, compiled code leaves at its next block
    /// head, and the loop settles before the next block: it ends the blocks
    /// of the pages that were written, or starts a new epoch where the
    /// memory does not name them (`Cpu::settle`).
    fn take_mail(&mut self) {
        let mail = match &self.shootdown {
            Some((shootdown, id)) => shootdown.take(*id),
            None => return,
        };
        if let Some(mail) = mail {
            let before = self.machine.tlbi.total();
            for invalidation in mail.invalidations {
                self.invalidate(invalidation);
            }
            let mailed = self.machine.tlbi.total() - before;
            self.machine.tlbi.mailed += mailed;
            self.moved += u64::from(mailed > 0 || mail.code);
            if mail.code {
                self.code_written = true;
            }
        }
    }

    /// The CPU runs no guest code and uses no translation until
    /// `back_in_loop`, so no other CPU has to wait for it (macos-m1 card
    /// #3672): it is out of its run loop, as in a device access. Whether it
    /// was in it.
    fn leave_loop(&self) -> bool {
        self.shootdown
            .as_ref()
            .is_some_and(|(shootdown, id)| shootdown.leave(*id))
    }

    /// The CPU goes back to where `leave_loop` found it. It takes the mail of
    /// that time before it uses a translation or runs a block again.
    fn back_in_loop(&mut self, was: bool) {
        if was && let Some((shootdown, id)) = &self.shootdown {
            shootdown.enter(*id);
        }
        self.take_mail();
    }

    /// Hand `invalidation` to the other CPUs, or code mail for `None`, and
    /// return when every one of them that runs has taken it
    /// (`shootdown.rs`). The caller holds no lock that another CPU could
    /// wait for.
    fn broadcast(&mut self, invalidation: Option<Invalidation>) {
        let Some((shootdown, id)) = self.shootdown.clone() else {
            return;
        };
        match invalidation {
            Some(Invalidation::CodePage(page)) => {
                self.machine.code_pages += 1;
                shootdown.post(id, Invalidation::CodePage(page));
            }
            Some(invalidation) => shootdown.post(id, invalidation),
            None => {
                self.machine.code_mails += 1;
                shootdown.post_code(id);
            }
        }
        let _stands = track::enter(track::What::Broadcast, 0);
        let started = std::time::Instant::now();
        let waited = shootdown.outstanding(id);
        if waited {
            // None of the others waits for this CPU while it waits itself
            // (macos-m1 card #3672).
            self.keep_part();
            let was = self.leave_loop();
            let mut wait = Wait::new();
            while shootdown.outstanding(id) {
                if wait.pause() {
                    // A kick that the head of a block overwrote.
                    shootdown.kick_outstanding(id);
                }
            }
            self.keep_all();
            self.back_in_loop(was);
        }
        let ns = started.elapsed().as_nanos() as u64;
        self.machine.wait_ns += ns;
        let waits = &mut self.machine.waits;
        match invalidation {
            Some(Invalidation::All) => waits.all.add(waited, ns),
            // A range is pages too.
            Some(Invalidation::Page { .. } | Invalidation::Range { .. }) => {
                waits.page.add(waited, ns)
            }
            Some(Invalidation::Asid(..) | Invalidation::Regime(_)) => waits.asid.add(waited, ns),
            Some(Invalidation::CodePage(_)) => waits.code_page.add(waited, ns),
            None => waits.code_mail.add(waited, ns),
        }
    }

    /// The CPU waits inside the block `running`, or inside none: until
    /// `keep_all` it uses no block and no code but that of this block.
    #[inline]
    fn keep_part(&self) {
        if let Some((store, cpu)) = &self.store {
            // SAFETY: a block is alive while the CPU runs it, and `running`
            // names none after that (`Cpu::run_record`).
            let part = unsafe { self.running.0.as_ref() }.map(|block| block.part);
            store.keep_part(*cpu, part);
        }
    }

    /// The wait of `keep_part` is over.
    #[inline]
    fn keep_all(&mut self) {
        if let Some((store, cpu)) = &self.store {
            self.parts_gone |= store.keep_all(*cpu);
        }
    }

    /// A store of this CPU ended translated code of some CPU in a page
    /// (`Memory::ended_code`): tell the others before the store completes,
    /// so that none runs a block of the page again without looking at the
    /// memory (3e DESIGN.md H11a). Chained code looks at nothing.
    #[inline]
    fn tell_code<M: Memory>(&mut self, memory: &M) {
        if self.shootdown.is_none() {
            return;
        }
        let ended = memory.ended_code();
        if ended != self.ended_code {
            self.ended_code = ended;
            // The CPU does not ask whether the code was its own (I3).
            self.code_written |= self.by_page;
            self.broadcast(None);
        }
    }

    fn page_bit(address: u64) -> (usize, u64) {
        let page = (address >> 12) as usize & (CODE_PAGE_BITS - 1);
        (page / 64, 1 << (page % 64))
    }

    /// The page of the physical address holds translated code from now on.
    fn mark_code(&mut self, address: u64) {
        if self.code_set.insert(address >> 12) {
            // No store of compiled code reaches the page straight (H11a).
            self.mmu.drop_writes(address);
            let (word, bit) = Self::page_bit(address);
            self.code_pages[word] |= bit;
            let count = &mut self.code_counts[(address >> 12) as usize & (CODE_PAGE_BITS - 1)];
            *count = count.saturating_add(1);
        }
    }

    /// The page of the physical address holds no translated code that is
    /// known to hold: a store of this CPU went into it.
    fn unmark_code(&mut self, address: u64) {
        if self.code_set.remove(&(address >> 12)) {
            if self.by_page {
                self.own_pages.push(address & !0xfff);
            }
            let count = &mut self.code_counts[(address >> 12) as usize & (CODE_PAGE_BITS - 1)];
            if *count != u8::MAX {
                *count -= 1;
                if *count == 0 {
                    let (word, bit) = Self::page_bit(address);
                    self.code_pages[word] &= !bit;
                }
            }
        }
    }

    /// The CPU keeps no translated code of the page of the physical address
    /// any more.
    fn forget_code(&mut self, address: u64) {
        let own = self.own_pages.len();
        self.unmark_code(address);
        self.own_pages.truncate(own);
    }

    /// Whether the page of the physical address can hold translated code.
    /// `false` is exact, and `true` asks `code_set`.
    #[inline(always)]
    fn maybe_code(&self, address: u64) -> bool {
        let (word, bit) = Self::page_bit(address);
        self.code_pages[word] & bit != 0
    }

    /// Whether a store into the page of the physical address hits translated
    /// code. With `by_page` its watch word says so, for the code of every
    /// CPU (macos-m1 card #3131, I3). The set of this CPU still counts for
    /// its own code: another write can have made the word even just now and
    /// not have named the page yet, and this store ends the blocks too.
    #[inline(always)]
    fn hits_code<M: Memory>(&self, memory: &M, address: u64) -> bool {
        self.holds_code(address) || (self.by_page && memory.holds_code(address) == Some(true))
    }

    /// Whether the page of the physical address holds translated code of
    /// this CPU, exactly.
    fn holds_code(&self, address: u64) -> bool {
        self.maybe_code(address) && self.code_set.contains(&(address >> 12))
    }

    /// Keep the page of `va`, whose TLB entry is `entry`, in the fast TLB
    /// of compiled code for the level of the access, when H7a lets it (the
    /// header): EL0 when `user`, which an unprivileged access of EL1 is too
    /// (card #1221). The caller found `entry` with the permission of that
    /// level.
    #[inline]
    fn fill_fast(&mut self, va: u64, entry: &vmlab_hv_tcg::tlb::Entry, write: bool, user: bool) {
        if self.mmu.fast().is_none() || entry.host == 0 {
            return;
        }
        // An inlined hit asks nothing of the low bits of the address (N10).
        // With the MMU off or SCTLR_EL1.A set, every block is strict and
        // its guards ask at least what Device memory asks. Otherwise only
        // the Rust paths check that alignment, so a Device page gets no
        // entry. A change of either bit flushes the TLB (`Mmu::sync`).
        let controls = self.mmu.controls();
        if entry.flags as u8 & mmu::flag::DEVICE != 0
            && controls.enabled
            && !controls.strict_alignment
        {
            return;
        }
        if write
            && (entry_watch(entry)
                .is_none_or(|watch| watch.load(Ordering::Relaxed) & vmlab_hv_tcg::WATCHED != 0)
                || self.holds_code(entry.phys))
        {
            return;
        }
        let level = usize::from(!user);
        let watch = if write { entry.watch } else { 0 };
        if let Some(fast) = self.mmu.fast_mut() {
            fast.fill_class(
                level,
                write,
                va,
                entry.host,
                watch,
                entry.phys,
                entry.span,
                entry.global,
                mmu::entry_index(entry.flags),
            );
        }
        // An EL1 entry of a page of EL0 (N1, `Mmu::set_pan`). The caller
        // found it with PAN in its need, so PAN is clear.
        if !user {
            self.mmu.note_fill(entry.flags as u8, write, va);
        }
    }

    /// A straight store of this CPU found the watch word of its page odd:
    /// its stamps move. The exclusive mark of this CPU is carried over them,
    /// as `store` carries it over a stamped write.
    #[cold]
    fn wrote_watched<M: Memory>(&mut self, memory: &mut M, phys: u64, bytes: usize) {
        let intact = self.exclusive.filter(|mark| {
            memory.reservation_generation(mark.phys, usize::from(mark.bytes)) == mark.generation
        });
        memory.wrote_straight(phys, bytes);
        self.own_writes += 1;
        if let Some(mark) = intact {
            self.exclusive = Some(Reservation {
                generation: memory.reservation_generation(mark.phys, usize::from(mark.bytes)),
                ..mark
            });
        }
    }

    /// `fill_fast` after an access of the general path made as EL0 when
    /// `user`, which may have filled the TLB with the page of `va`.
    #[cold]
    fn fill_fast_after(&mut self, va: u64, bytes: u64, kind: Kind, user: bool) {
        if self.mmu.fast().is_none() {
            return;
        }
        if let Some(&entry) = self.mmu.hit_host(va, bytes, self.mmu.need(kind, user)) {
            self.fill_fast(va, &entry, kind == Kind::Write, user);
        }
    }

    /// Whether the bytes at `spot` are in a page that holds translated code.
    fn is_code<M: Memory>(&self, memory: &M, spot: Spot, bytes: u8) -> bool {
        self.hits_code(memory, spot.first)
            || (spot.in_first < usize::from(bytes) && self.hits_code(memory, spot.second))
    }

    /// A store of this CPU reached the memory, in `writes` parts. `code`: it
    /// went into a page of translated code. The page is one no more: its
    /// blocks do not pass their stamp, and translating one marks it again.
    fn wrote(&mut self, address: u64, spot: Spot, bytes: u8, value: u128, code: bool) {
        let crossed = spot.in_first < usize::from(bytes);
        self.own_writes += 1 + u64::from(crossed);
        if code {
            self.code_written = true;
            self.unmark_code(spot.first);
            if crossed {
                self.unmark_code(spot.second);
            }
        }
        if let Some(log) = &mut self.log {
            log.push(Access {
                address,
                bytes,
                value,
                write: true,
            });
        }
    }

    /// Where the `bytes` bytes at the virtual address `va` are, for an
    /// access of `kind` made as EL0 when `user`.
    #[inline(always)]
    fn resolve<M: Memory>(
        &mut self,
        memory: &mut M,
        va: u64,
        bytes: u8,
        kind: Kind,
        user: bool,
    ) -> Result<Spot, Fault> {
        if let Some((first, _)) = self.mmu.hit(va, bytes.into(), self.mmu.need(kind, user)) {
            return Ok(Spot {
                first,
                in_first: bytes.into(),
                second: 0,
            });
        }
        self.resolve_slow(memory, va, bytes, kind, user)
    }

    #[cold]
    fn resolve_slow<M: Memory>(
        &mut self,
        memory: &mut M,
        va: u64,
        bytes: u8,
        kind: Kind,
        user: bool,
    ) -> Result<Spot, Fault> {
        let (first, _) = self
            .mmu
            .translate(memory, va, kind, user)
            .map_err(|miss| Fault::of(miss, va))?;
        let in_first = (0x1000 - (va & 0xfff)).min(u64::from(bytes)) as usize;
        let mut spot = Spot {
            first,
            in_first,
            second: 0,
        };
        if in_first < usize::from(bytes) {
            // The rest is in the next page, which has a translation of its
            // own. A fault there names the first address of that page.
            let next = va.wrapping_add(in_first as u64);
            spot.second = self
                .mmu
                .translate(memory, next, kind, user)
                .map_err(|miss| Fault::of(miss, next))?
                .0;
        }
        Ok(spot)
    }

    /// Whether an access at `va` that is not aligned to its size takes an
    /// alignment fault: with SCTLR_EL1.A, and in Device memory. The order
    /// of the faults is what the lockstep found on QEMU:
    ///
    /// - While the MMU is off all memory is Device memory, and the fault
    ///   comes before every other one, also for an address that is wider
    ///   than a physical address. With SCTLR_EL1.A it comes first too.
    /// - In Device memory it comes after the faults of the walk for the
    ///   page (translation, address size, access flag) and before the
    ///   permission fault of the page.
    /// - The page of the first byte decides. An access that crosses from
    ///   Normal memory into Device memory does not fault.
    ///
    /// - E0PD (N15 of phase-aarch64-v8x) comes before it for an access of
    ///   EL0 (`user`), as on QEMU's `max` (the lockstep of card Y6).
    ///
    /// `false` where another fault comes first: the access itself reports
    /// that one.
    /// `device`: the alignment in bytes that Device memory asks of the
    /// access, which is none for a structure of vector registers.
    #[cold]
    fn unaligned_faults<M: Memory>(
        &mut self,
        memory: &mut M,
        va: u64,
        kind: Kind,
        device: u8,
        user: bool,
    ) -> bool {
        let controls = *self.mmu.controls();
        if !controls.enabled || controls.strict_alignment {
            return true;
        }
        if user && controls.e0pd_faults(controls.untagged(va, false)) {
            return false;
        }
        va & (u64::from(device.max(1)) - 1) != 0
            && match self.mmu.page(memory, va, kind) {
                Ok(page) => page.flags & mmu::flag::DEVICE != 0,
                // Device memory of stage 1 faults before stage 2 translates
                // the address, as on QEMU's `max` (the lockstep `el2-s2` of
                // card Z20 of phase asahi).
                Err(Miss::Fault(mmu::Fault {
                    stage2: Some(stage2),
                    ..
                })) => !stage2.s1ptw && stage2.s1_flags & mmu::flag::DEVICE != 0,
                Err(_) => false,
            }
    }

    /// The alignment fault of an access at `va` that `unaligned_faults`
    /// found: one of stage 2 where only the memory type of stage 2 makes
    /// the page Device memory, as QEMU's `max` takes it to EL2 (the lockstep
    /// `el2-s2` of card Z20 of phase asahi), else one of stage 1.
    ///
    /// That one comes after the permission faults of both stages, as on
    /// QEMU's `max`: stage 1 has decided before stage 2 gives the memory
    /// type. An access of EL0 when `user`, of `bytes` bytes. The fault and
    /// the address for FAR.
    #[cold]
    fn alignment_fault<M: Memory>(
        &mut self,
        memory: &mut M,
        va: u64,
        kind: Kind,
        user: bool,
        bytes: u8,
    ) -> (mmu::Fault, u64) {
        let controls = *self.mmu.controls();
        if controls.stage2.is_none() || !controls.enabled || controls.strict_alignment {
            return (mmu::Fault::ALIGNMENT, va);
        }
        let s1 = match Mmu::walk_stages_with(&controls, memory, va, kind == Kind::Execute, false) {
            Ok(s1) if s1.flags & mmu::flag::DEVICE == 0 => s1,
            _ => return (mmu::Fault::ALIGNMENT, va),
        };
        let need = self.mmu.need(kind, user);
        if (!mmu::allows(s1.flags, need) || self.mmu.translate(memory, va, kind, user).is_err())
            && let Ok(fault) = Mmu::permission_fault(&controls, memory, va, kind, need)
        {
            return (fault, va);
        }
        // An access that leaves its 4K page: QEMU translates the next page
        // first, and takes the alignment fault as one of stage 1.
        let in_first = 0x1000 - (va & 0xfff);
        if u64::from(bytes) > in_first {
            self.crossed_stage2_device = true;
            let next = va.wrapping_add(in_first);
            if let Err(Miss::Fault(fault)) = self.mmu.translate(memory, next, kind, user) {
                return (fault, next);
            }
            return (mmu::Fault::ALIGNMENT, va);
        }
        (
            mmu::Fault::ALIGNMENT.in_stage2(s1.page | (va & 0xfff), false, s1.flags, s1.level),
            va,
        )
    }

    fn read_at<M: Memory>(
        &mut self,
        memory: &mut M,
        va: u64,
        spot: Spot,
        part: &mut [u8],
    ) -> Result<(), Fault> {
        if spot.in_first == part.len() {
            return self
                .read_phys(memory, spot.first, part)
                .map_err(|error| Fault::memory(error, va));
        }
        let (low, high) = part.split_at_mut(spot.in_first);
        memory
            .read(spot.first, low)
            .map_err(|error| Fault::memory(error, va))?;
        memory
            .read(spot.second, high)
            .map_err(|error| Fault::memory(error, va.wrapping_add(spot.in_first as u64)))?;
        Ok(())
    }

    fn write_at<M: Memory>(
        &mut self,
        memory: &mut M,
        va: u64,
        spot: Spot,
        part: &[u8],
    ) -> Result<(), Fault> {
        if spot.in_first == part.len() {
            return self
                .write_phys(memory, spot.first, part)
                .map_err(|error| Fault::memory(error, va));
        }
        let (low, high) = part.split_at(spot.in_first);
        memory
            .write(spot.first, low)
            .map_err(|error| Fault::memory(error, va))?;
        memory
            .write(spot.second, high)
            .map_err(|error| Fault::memory(error, va.wrapping_add(spot.in_first as u64)))?;
        Ok(())
    }

    /// Read an access of a block that is inside one page. On a machine of
    /// several CPUs a device access runs with this CPU out of its run loop,
    /// so that no other CPU waits for the device to post to it, and the
    /// CPU takes its mail after it, before the block uses a translation
    /// again (`shootdown.rs`, 3e card T3-D4). An access over two pages
    /// does not leave: its second page was translated before the first
    /// was read.
    #[inline]
    fn read_phys<M: Memory>(
        &mut self,
        memory: &mut M,
        phys: u64,
        bytes: &mut [u8],
    ) -> vmlab_hv_tcg::Result<()> {
        let Some((shootdown, id)) = &self.shootdown else {
            return memory.read(phys, bytes);
        };
        let mut away = InDevice {
            away: crate::shootdown::Away::new(shootdown, *id),
            side: &*self,
        };
        let result = memory.read_device(phys, bytes, &mut away);
        if away.away.left {
            self.keep_all();
            self.take_mail();
        }
        result
    }

    /// Write an access of a block that is inside one page, as `read_phys`.
    #[inline]
    fn write_phys<M: Memory>(
        &mut self,
        memory: &mut M,
        phys: u64,
        bytes: &[u8],
    ) -> vmlab_hv_tcg::Result<()> {
        let Some((shootdown, id)) = &self.shootdown else {
            return memory.write(phys, bytes);
        };
        let mut away = InDevice {
            away: crate::shootdown::Away::new(shootdown, *id),
            side: &*self,
        };
        let result = memory.write_device(phys, bytes, &mut away);
        if away.away.left {
            self.keep_all();
            self.take_mail();
        }
        result
    }

    fn load<M: Memory>(
        &mut self,
        memory: &mut M,
        address: u64,
        bytes: u8,
        exclusive: bool,
        user: bool,
    ) -> Result<u128, Fault> {
        let spot = self.resolve(memory, address, bytes, Kind::Read, user)?;
        let mut buffer = [0u8; 16];
        let part = &mut buffer[..usize::from(bytes)];
        if exclusive {
            self.machine.exclusive_loads += 1;
            // A failed load leaves the monitor as it was. An exclusive load
            // is aligned, so it is in one page.
            let generation = memory
                .load_reserved(spot.first, part)
                .map_err(|error| Fault::memory(error, address))?;
            let value = u128::from_le_bytes(buffer);
            self.exclusive = Some(Reservation {
                address,
                phys: spot.first,
                bytes,
                generation,
            });
            self.exclusive_value = value as u64;
            if bytes == 16 {
                self.exclusive_high = (value >> 64) as u64;
            }
        } else {
            self.read_at(memory, address, spot, part)?;
        }
        let value = u128::from_le_bytes(buffer);
        if let Some(log) = &mut self.log {
            log.push(Access {
                address,
                bytes,
                value,
                write: false,
            });
        }
        Ok(value)
    }

    /// `single`: the block is one instruction, which makes its stores also
    /// into a page of translated code.
    fn store<M: Memory>(
        &mut self,
        memory: &mut M,
        address: u64,
        bytes: u8,
        value: u128,
        user: bool,
        single: bool,
    ) -> Result<(), Unstored> {
        let spot = self.resolve(memory, address, bytes, Kind::Write, user)?;
        let code = self.is_code(memory, spot, bytes);
        if code && !single {
            return Err(Unstored::Retry);
        }
        let buffer = value.to_le_bytes();
        let part = &buffer[..usize::from(bytes)];
        match self.exclusive {
            None => self.write_at(memory, address, spot, part)?,
            Some(reservation) => {
                // The store moves the write generation of its granules, and
                // those can be the reserved ones. A reservation that was
                // intact takes the new generation. No lock is taken (card
                // #1232): a stamped write of another CPU that lands between
                // the check and the new generation is taken for our own, and
                // the compare and exchange of the exclusive store still fails
                // when that write changed the value. One that wrote the same
                // value back is the accepted ABA case (the module comment).
                let len = usize::from(reservation.bytes);
                let intact =
                    memory.reservation_generation(reservation.phys, len) == reservation.generation;
                self.write_at(memory, address, spot, part)?;
                if intact {
                    self.exclusive = Some(Reservation {
                        generation: memory.reservation_generation(reservation.phys, len),
                        ..reservation
                    });
                }
            }
        }
        self.wrote(address, spot, bytes, value, code);
        self.tell_code(memory);
        Ok(())
    }

    /// An LSE atomic of `bytes` bytes at `address`, which the guard of its
    /// instruction found aligned: the value that the memory held. It is
    /// one access that writes, also for a compare that fails and writes
    /// nothing, so its permission and its faults are those of a store
    /// (the leader agrees, phase-aarch64-v8x Y4). It is made by the memory
    /// as one operation against every other CPU (`Memory::atomic`), and
    /// keeps the exclusive mark of this CPU as a store of this CPU does.
    /// The log gets the read and, when it wrote, the write.
    #[allow(clippy::too_many_arguments)]
    fn atomic<M: Memory>(
        &mut self,
        memory: &mut M,
        address: u64,
        bytes: u8,
        op: vmlab_hv_tcg::Rmw,
        operand: u128,
        user: bool,
        single: bool,
    ) -> Result<u128, Unstored> {
        self.machine.atomics += 1;
        let spot = self.resolve(memory, address, bytes, Kind::Write, user)?;
        let code = self.is_code(memory, spot, bytes);
        if code && !single {
            return Err(Unstored::Retry);
        }
        let len = usize::from(bytes);
        let intact = self.exclusive.map(|reservation| {
            memory.reservation_generation(reservation.phys, usize::from(reservation.bytes))
                == reservation.generation
        });
        let old = memory
            .atomic(spot.first, len, op, operand)
            .map_err(|error| Fault::memory(error, address))?;
        if let Some(log) = &mut self.log {
            log.push(Access {
                address,
                bytes,
                value: old,
                write: false,
            });
        }
        if let Some(new) = op.apply(old, operand, len) {
            if let (Some(true), Some(reservation)) = (intact, self.exclusive) {
                self.exclusive = Some(Reservation {
                    generation: memory
                        .reservation_generation(reservation.phys, usize::from(reservation.bytes)),
                    ..reservation
                });
            }
            self.wrote(address, spot, bytes, new, code);
            self.nudge();
        }
        self.tell_code(memory);
        Ok(old)
    }

    /// `DC ZVA`: zeros in the block of `ZERO_BLOCK` bytes that holds
    /// `address`. `single` as for `store`.
    fn zero<M: Memory>(
        &mut self,
        memory: &mut M,
        address: u64,
        user: bool,
        single: bool,
    ) -> Result<(), Unstored> {
        let base = address & !(ZERO_BLOCK as u64 - 1);
        // The block is aligned to its size, so it is in one page. A fault
        // names the address that the instruction gave, as QEMU's does.
        let spot =
            self.resolve(memory, base, 1, Kind::Write, user)
                .map_err(|fault| match fault {
                    Fault::Abort(fault, _) => Fault::Abort(fault, address),
                    host => host,
                })?;
        let code = self.is_code(memory, spot, 1);
        if code && !single {
            return Err(Unstored::Retry);
        }
        // An external abort names the first byte of the block.
        memory
            .write(spot.first, &[0u8; ZERO_BLOCK])
            .map_err(|error| Fault::memory(error, base))?;
        self.own_writes += 1;
        if code {
            self.code_written = true;
            self.unmark_code(spot.first);
        }
        self.tell_code(memory);
        self.log_zero(address);
        Ok(())
    }

    /// Write `bytes` at `va`, inside one page, as an instruction that is a
    /// block of its own (card #3485).
    fn fill<M: Memory>(
        &mut self,
        memory: &mut M,
        va: u64,
        bytes: &[u8],
        user: bool,
    ) -> Result<(), Fault> {
        let spot = self.resolve(memory, va, 1, Kind::Write, user)?;
        let code = self.is_code(memory, spot, 1);
        self.write_phys(memory, spot.first, bytes)
            .map_err(|error| Fault::memory(error, va))?;
        self.own_writes += 1;
        if code {
            self.code_written = true;
            self.unmark_code(spot.first);
        }
        self.tell_code(memory);
        Ok(())
    }

    /// The zeroed block of `address` in the log: four stores of 16 bytes.
    fn log_zero(&mut self, address: u64) {
        if let Some(log) = &mut self.log {
            log.extend(zero_accesses(address));
        }
    }

    /// Whether the store wrote, and whether it reports success. The two are
    /// the same thing unless the store is smaller than the value of its
    /// load: QEMU then writes where the low bytes agree and reports failure
    /// unless the whole value agrees, and so does this.
    fn store_exclusive<M: Memory>(
        &mut self,
        memory: &mut M,
        address: u64,
        bytes: u8,
        value: u128,
        user: bool,
        single: bool,
    ) -> Result<(bool, bool), Unstored> {
        self.machine.exclusive_stores += 1;
        let done = self.store_exclusive_inner(memory, address, bytes, value, user, single);
        self.tell_code(memory);
        done
    }

    fn store_exclusive_inner<M: Memory>(
        &mut self,
        memory: &mut M,
        address: u64,
        bytes: u8,
        value: u128,
        user: bool,
        single: bool,
    ) -> Result<(bool, bool), Unstored> {
        // QEMU keeps "no mark" as the address 2^64 - 1, so for it a store
        // there is at the marked address also without a mark, and is an
        // access that can fault. The architecture leaves open whether an
        // exclusive store that fails takes the fault of its access, so the
        // same is done here. Such a store never writes.
        let marked = self.exclusive.map_or(u64::MAX, |mark| mark.address);
        if marked != address {
            // Another address: no memory is looked at.
            self.exclusive = None;
            return Ok((false, false));
        }
        // From here the store is an access. One that faults leaves the
        // mark, as its instruction did not complete.
        if address & (u64::from(bytes) - 1) != 0 {
            return Err(Unstored::ReadFault(Fault::Abort(
                mmu::Fault::ALIGNMENT,
                address,
            )));
        }
        // The store is aligned, so it is in one page. It is an access that
        // writes, also when it then finds another value and writes nothing.
        let spot = self.resolve(memory, address, bytes, Kind::Write, user)?;
        let code = self.is_code(memory, spot, bytes);
        if code && !single {
            return Err(Unstored::Retry);
        }
        let phys = spot.first;
        let buffer = value.to_le_bytes();
        let part = &buffer[..usize::from(bytes)];
        let Some(reservation) = self.exclusive else {
            // No mark, at the address 2^64 - 1: an access that writes
            // nothing, as above.
            let mut now = [0u8; 16];
            memory
                .read(phys, &mut now[..usize::from(bytes)])
                .map_err(|error| Fault::memory(error, address))?;
            return Ok((false, false));
        };
        let expected = u128::from(self.exclusive_value) | u128::from(self.exclusive_high) << 64;
        let mask = bits_mask(bytes);
        // The memory is to hold the value as far as the store reaches. It
        // reports success only when that is the whole value: 64 bits, or 128
        // for a pair of 64-bit registers.
        let whole = bytes == 16 || expected & mask == u128::from(self.exclusive_value);
        // No stamped write reached the granules of the load, and then one
        // compare and exchange of the host against the value of the load
        // (card #1232): no lock of the machine is taken. A store of another
        // CPU that changed the value fails the exchange. A store that wrote
        // the same value back, also one between the check of the generation
        // and the exchange, is taken as one made before the load, as QEMU's
        // compare and exchange does. That is the ABA case, which the
        // architecture forbids and the operator accepted.
        let intact = memory
            .reservation_generation(reservation.phys, usize::from(reservation.bytes))
            == reservation.generation;
        let wrote = intact
            && memory
                .compare_and_store(
                    phys,
                    &(expected & mask).to_le_bytes()[..usize::from(bytes)],
                    part,
                )
                .map_err(|error| Fault::memory(error, address))?;
        // The store completed, written or not: the mark ends.
        self.exclusive = None;
        if wrote {
            self.wrote(address, spot, bytes, value, code);
            self.nudge();
        }
        Ok((wrote, wrote && whole))
    }
}

/// A load or a store that has no code of its own in the block form: one of
/// 16 bytes, an exclusive one, or an atomic read-modify-write.
#[derive(Clone, Copy, Debug)]
enum Access16 {
    /// An LSE atomic (`Event::AtomicMemory`): `result` gets the old value.
    /// `op` is a code of `lift::atomic`. Its alignment is always asked by a
    /// guard before it, so it asks nothing of Device memory.
    Atomic {
        address: Slot,
        operands: [Place; 2],
        result: Place,
        bytes: u8,
        op: u8,
        unprivileged: bool,
        exit: u32,
    },
    Read {
        address: Slot,
        result: Place,
        bytes: u8,
        exclusive: bool,
        /// The access is made as EL0, whatever the level.
        unprivileged: bool,
        /// The alignment that Device memory asks of it (`device_faults`).
        device: u8,
        exit: u32,
    },
    Write {
        address: Slot,
        value: Place,
        bytes: u8,
        /// The word of the result of an exclusive store.
        exclusive: Option<Slot>,
        unprivileged: bool,
        device: u8,
        exit: u32,
    },
}

/// The bit of `Op::aux` of a load or a store that is made as EL0
/// (`LDTR`, `STTR`). Compiled code looks such an access up in the EL0
/// tables of the fast TLB, whatever the level of the block (card #1221).
const UNPRIVILEGED: u8 = jit::emit::USER_ACCESS;
/// The bits of `Op::aux` of a load or a store that hold the alignment that
/// Device memory asks of it, less one: a mask of the low bits of the
/// address (card S4). The emitter does not read them: in a context
/// without `Context::strict`, the only one that sets them, a Device page
/// gets no entry in the fast TLB (`Side::fill_fast`), so an access of one
/// always reaches the Rust path, which checks them.
const DEVICE_MASK: u8 = 0x0f;
const _: () = assert!(UNPRIVILEGED & jit::emit::OWNER == 0 && DEVICE_MASK & !jit::emit::OWNER == 0);

/// Where a block can leave before its end.
#[derive(Clone, Debug)]
struct Leave {
    /// The operations that compute what `outputs` needs and the block has
    /// not computed when it leaves here. They run only when it does: the
    /// path on which every access succeeds computes nothing for an exit
    /// (card S4). Pure operations and helper calls. A range of
    /// `Body::leave_ops`: the lists of the leaves of a block are lists
    /// of the block, so that a translation makes no heap call for each
    /// leave (card #1282).
    ops: std::ops::Range<u32>,
    /// Words of the frame, register slot: the inputs that only `ops` read,
    /// copied in from the state, which a block changes only at its end. A
    /// range of `Body::leave_inputs`.
    inputs: std::ops::Range<u32>,
    /// Register slot, words of the frame: copied out when the block leaves
    /// here. A range of `Body::leave_outputs`.
    outputs: std::ops::Range<u32>,
    /// The distance in bytes from the entry of the block to the instruction
    /// that did not complete: the PC when the block leaves here.
    at: u64,
    /// The instructions of the block that are complete here.
    completed: u32,
    /// The word of the address of an alignment fault.
    address: Option<Slot>,
    class: ExceptionClass,
    /// A side exit of a superblock (3e DESIGN.md J14): the guard of a
    /// conditional branch that the block went on after. Its instructions
    /// are complete with the branch, its outputs are the registers after
    /// it, and `at` is the other target of the branch. It ends the block as
    /// its end does, with no exception.
    side: bool,
}

/// The items of `list` in `range`, a range of a leave (`Leave::ops`).
#[inline]
fn part<'a, T>(list: &'a [T], range: &std::ops::Range<u32>) -> &'a [T] {
    &list[range.start as usize..range.end as usize]
}

/// Why an effect did not complete.
#[derive(Clone)]
enum Failed {
    /// The condition of a guard did not hold, and the guard names no
    /// exception.
    Guard,
    /// A load or a store, and whether it is a store.
    Access(Fault, bool),
    /// A store into a page of translated code, in a block of more than one
    /// instruction.
    Retry,
}

impl Failed {
    fn store(refused: Unstored) -> Self {
        match refused {
            Unstored::Retry => Self::Retry,
            Unstored::Fault(fault) => Self::Access(fault, true),
            Unstored::ReadFault(fault) => Self::Access(fault, false),
        }
    }
}

/// Why a block left before its end.
enum Halt {
    Stop(Stop),
    /// The CPU took an exception or an interrupt without an instruction of
    /// the block. It costs one instruction of a budget, so that a guest
    /// with a broken vector does not hold the loop for ever.
    Taken,
    /// An instruction of the block takes this exception. The registers are
    /// those before it.
    Raise(Exception),
    /// A store into a page that holds translated code, in a block of more
    /// than one instruction. Nothing of the instruction is lost: the loop
    /// runs it alone and then drops the translated blocks.
    Retry,
    /// The block left through a side exit of a superblock (3e DESIGN.md
    /// J14): it ended there as at its end, with the PC at the other target
    /// of the branch, and the loop runs no last instruction of it. `ended`
    /// turns it into no halt.
    Branch,
}

/// A halt as the loop takes it, and whether the block ran to its end, where
/// the loop runs its last instruction: a side exit (J14) is the end of a
/// run with no halt and no last instruction.
fn ended(halt: Option<Halt>) -> (Option<Halt>, bool) {
    match halt {
        Some(Halt::Branch) => (None, false),
        halt => (halt, true),
    }
}

/// Why a block was translated (3e DESIGN.md J11).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Origin {
    /// The CPU never translated the code at its physical address in its
    /// context before.
    #[default]
    First,
    /// The CPU had a block for it whose code stamp no longer held: a write
    /// into its page, or an epoch whose check failed.
    Invalidated,
    /// The CPU had translated it before, and the store of the cache dropped
    /// that block, or a reset of the state dropped every block.
    Evicted,
}

/// The most arguments of a helper.
const CALL_ARGUMENTS: usize = 8;
/// The most results of a helper call. The lifter makes calls of one.
const CALL_RESULTS: usize = 2;

/// A list of at most `N` items, held in place: the arguments and the
/// results of a helper call take no heap call (card #1282).
#[derive(Clone, Copy, Debug)]
struct Inline<T: Copy + Default, const N: usize> {
    items: [T; N],
    len: u8,
}

impl<T: Copy + Default, const N: usize> Inline<T, N> {
    fn as_slice(&self) -> &[T] {
        &self.items[..usize::from(self.len)]
    }
}

impl<T: Copy + Default, const N: usize> std::ops::Deref for Inline<T, N> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        self.as_slice()
    }
}

impl<'a, T: Copy + Default, const N: usize> IntoIterator for &'a Inline<T, N> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.as_slice().iter()
    }
}

/// The caller checked the count: more than `N` items is a defect.
impl<T: Copy + Default, const N: usize> FromIterator<T> for Inline<T, N> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        let mut list = Self {
            items: [T::default(); N],
            len: 0,
        };
        for item in iter {
            list.items[usize::from(list.len)] = item;
            list.len += 1;
        }
        list
    }
}

/// One helper call of a block. Its place among the operations is that of
/// its `Code::Call`.
#[derive(Clone, Copy)]
struct Call {
    function: HelperFn,
    /// The call is `flags::CONDITION`, which the JIT can make inline (3e
    /// DESIGN.md H8c).
    condition: bool,
    /// The function that compiled code calls with the words of the
    /// arguments in registers, for a helper that has one (3e DESIGN.md J13).
    registers: Option<crate::helpers::InRegisters>,
    /// The access of the state that compiled code makes in place of the call
    /// (card #3123).
    state: Option<jit::StateAccess>,
    /// The words of the arguments.
    args: Inline<Place, CALL_ARGUMENTS>,
    /// The words of each result, with the mask of its type.
    results: Inline<(Place, u128), CALL_RESULTS>,
}

fn host(message: &str) -> Stop {
    Stop::Host(message.to_string())
}

fn narrow(value: usize) -> Result<u32, Stop> {
    u32::try_from(value).map_err(|_| host("a block with too many slots"))
}

/// The mask of the type of a scalar that a helper fills.
fn result_mask(graph: &Graph, id: ScalarId) -> u128 {
    match graph.scalars[id].ty {
        ScalarType::Bits(width) => mask(width),
        ScalarType::Bool => 1,
        ScalarType::Integer => u128::MAX,
    }
}

/// The cold path of an exit: its operations and the inputs only they read,
/// as ranges of the lists of the leaves (`Leave::ops`, `Leave::inputs`).
type ColdPath = (std::ops::Range<u32>, std::ops::Range<u32>);

/// What `compile` gathers beside the operations of the block. The block
/// takes a copy of each list of its own size.
#[derive(Default)]
struct Parts {
    accesses: Vec<Access16>,
    leaves: Vec<Leave>,
    /// The lists that the leaves of the block take ranges of.
    leave_ops: Vec<Op>,
    leave_inputs: Vec<(Place, u32)>,
    leave_outputs: Vec<(u32, Place)>,
    /// The side exits of a superblock, as the emitter takes them (J14).
    sides: Vec<jit::Side>,
    calls: Vec<Call>,
    inputs: Vec<(Place, u32)>,
    op_counts: Option<Vec<usize>>,
    /// The scalars that one `emit` or `emit_cold` schedules.
    scheduled: Vec<ScalarId>,
}

impl Parts {
    fn clear(&mut self) {
        self.accesses.clear();
        self.leaves.clear();
        self.leave_ops.clear();
        self.leave_inputs.clear();
        self.leave_outputs.clear();
        self.sides.clear();
        self.calls.clear();
        self.inputs.clear();
        self.op_counts = None;
    }
}

/// The buffers of a translation, which the CPU keeps from one block to the
/// next (3e DESIGN.md J11): the block that the lifter fills, the lowering
/// and what `compile` gathers. Once they have grown to the size of the
/// blocks, a translation makes heap calls only for the lists that the block
/// it makes keeps.
#[derive(Default)]
struct Translator {
    block: BlockOf<A64Exit>,
    spare: crate::lift::builder::Spare,
    prune: dce::PruneBuffers,
    lowering: Lowering,
    parts: Parts,
    seen: Vec<bool>,
    leave_of: Vec<Option<u32>>,
    roots: Vec<ScalarId>,
    /// The block that was lifted last, and what its record keeps of it.
    lifted: Body,
    numbers: Numbers,
    /// The frame that every compiled block of the CPU works in (card #3125),
    /// of `FRAME_WORDS` words while the JIT is on, empty before. It does not
    /// move while code runs. No block reads a word that it did not write,
    /// so it holds nothing from one block to the next.
    run_frame: Vec<u64>,
    /// The blocks that were lifted again from the words of their records,
    /// and the time that it took (card #3125).
    again: u64,
    again_ns: u64,
    /// Blocks that were lifted again (`Again`), and whether `lifted` is one
    /// that goes there when another block takes its place.
    kept_again: Again,
    from_again: bool,
}

/// The entries of `Again`.
const AGAIN: usize = 1 << 8;

/// The blocks that a CPU lifted again last, each at the place of its
/// address (card #3125): a guest leaves the same blocks by a fault again
/// and again, those that copy to and from the memory of a process first of
/// all. An entry is taken only for a record with the same source and the
/// same words, so none has to go when code changes.
#[derive(Default)]
struct Again(Vec<Body>);

impl Again {
    /// Change `lifted` with the entry at the place of `source`.
    fn swap(&mut self, source: &Source, lifted: &mut Body) {
        if self.0.is_empty() {
            self.0.resize_with(AGAIN, Body::default);
        }
        std::mem::swap(&mut self.0[Self::index(source)], lifted);
    }

    /// Whether the entry at the place of `source` is the block of `words`.
    fn has(&self, source: &Source, words: &[u32]) -> bool {
        self.0
            .get(Self::index(source))
            .is_some_and(|body| body.source == Some(*source) && body.words == words)
    }

    fn index(source: &Source) -> usize {
        let word = source.phys >> 2;
        (word ^ word >> 10) as usize % AGAIN
    }
}

/// The joins of a superblock, and those of them with a side exit (3e
/// DESIGN.md J14).
struct Joined {
    joins: u64,
    sides: u64,
}

impl Translator {
    /// Lift the block of `source`, which is entered at `pc`, into
    /// `lifted`, with what its record keeps in `numbers`. `fetch` gives the
    /// word at a distance from the entry, or none where the block ends
    /// before it. What the lift makes is a function of `source` and of the
    /// words: of `pc` it reads the place in the page. It reads nothing of the
    /// CPU, since a block can be lifted again on another one.
    fn lift(
        &mut self,
        source: Source,
        pc: u64,
        mut fetch: impl FnMut(u64) -> Result<Option<u32>, Refused>,
        mut counts: Option<&mut BlockCounts>,
    ) -> Result<Joined, Refused> {
        let features = source.features;
        let has = |bit: u8| source.flags & bit != 0;
        let limit = if has(flag::SINGLE) {
            1
        } else {
            BLOCK_INSTRUCTIONS
        };
        // A block that was lifted again stays for its next exit.
        if std::mem::take(&mut self.from_again)
            && let Some(last) = self.lifted.source
        {
            self.kept_again.swap(&last, &mut self.lifted);
        }
        self.lifted.source = None;
        self.lifted.words.clear();
        // The lifter fills the block of the translation before, which the
        // translator keeps (3e DESIGN.md J11).
        let mut builder = Builder::with_block(
            std::mem::take(&mut self.block),
            std::mem::take(&mut self.spare),
            source.context,
            pc,
        );
        builder.set_features(features);
        builder.set_bti(has(flag::BTI));
        builder.set_inline_pac(has(flag::INLINE_PAC));
        let mut at = pc;
        let mut count = 0;
        let mut ldp_x = 0;
        let mut stp_x = 0;
        let mut joins = 0u64;
        let mut sides = 0usize;
        while let Some(word) = fetch(at.wrapping_sub(pc))? {
            self.lifted.words.push(word);
            builder.begin(at);
            let lifted = match decode_for(word, features) {
                Some(decoded) => {
                    let lifted = lift(&mut builder, &decoded);
                    if counts.is_some() && !matches!(lifted, Lifted::Unsupported) {
                        match decoded.record {
                            Record::LDPXi | Record::LDPXpost | Record::LDPXpre => ldp_x += 1,
                            Record::STPXi | Record::STPXpost | Record::STPXpre => stp_x += 1,
                            _ => {}
                        }
                    }
                    lifted
                }
                // `SMC` needs EL3 in the LLVM tables, so no selected record
                // matches it. The machine serves it as it serves `HVC`.
                None if word & 0xffe0_001f == 0xd400_0003 => {
                    builder.trap(Trap::Smc((word >> 5) as u16));
                    Lifted::Branch
                }
                None => {
                    builder.trap(Trap::Unknown(word));
                    Lifted::Branch
                }
            };
            match lifted {
                Lifted::Next => {
                    count += 1;
                    at = at.wrapping_add(4);
                }
                Lifted::Branch => {
                    count += 1;
                    at = at.wrapping_add(4);
                    // J14: a direct branch to a later place of the page goes
                    // on in this block. Both targets stay inside the bytes
                    // that the code stamp of the block covers, from its
                    // entry to the end of its page.
                    let room = 0x1000 - (pc & 0xfff);
                    let joined = (has(flag::JOINS) && count < limit)
                        .then(|| builder.join(|distance| distance < room, sides < SIDE_EXITS))
                        .flatten();
                    match joined {
                        Some((target, side)) => {
                            sides += usize::from(side);
                            joins += 1;
                            at = target;
                            continue;
                        }
                        None => break,
                    }
                }
                Lifted::Unsupported if count == 0 => {
                    let record = decode_for(word, features).map(|decoded| decoded.record);
                    return Err(Refused::Stop(match record {
                        Some(record) => Stop::Unimplemented { pc, record },
                        None => host("a word without a record has no lifter"),
                    }));
                }
                // The block ends before the instruction.
                Lifted::Unsupported => {
                    builder.unbegin();
                    break;
                }
            }
            // A block stays inside one page, so that the page of its code
            // names it for a later invalidation.
            if count >= limit || at & 0xfff == 0 {
                break;
            }
        }
        let onward = builder.onward();
        let (mut block, spare) = builder.finish_keeping(at);
        self.spare = spare;
        let done = compile_with(count, &mut block, self, counts.as_deref_mut());
        self.spare.keep(&mut block);
        block.clear();
        self.block = block;
        done.map_err(Refused::Stop)?;
        if let Some(counts) = counts {
            counts.ldp_x += ldp_x;
            counts.stp_x += stp_x;
        }
        self.numbers.of(&self.lifted);
        self.lifted.onward = Some(onward);
        self.lifted.source = Some(source);
        Ok(Joined {
            joins,
            sides: sides as u64,
        })
    }

    /// Drop every whole block.
    fn forget(&mut self) {
        self.lifted.source = None;
        self.kept_again = Again::default();
        self.from_again = false;
    }

    /// Have the whole block of the record `block` in `lifted`: it is the
    /// block that was lifted last, or is lifted again from the words of its
    /// record. The memory of the guest is not read: its code there can have
    /// changed since the compile (`record`).
    fn lift_again(&mut self, block: &Compiled) -> Result<(), Stop> {
        let source = block.source();
        if self.lifted.source == Some(source) && self.lifted.words == block.words() {
            return Ok(());
        }
        if self.kept_again.has(&source, block.words()) {
            // The block in `lifted` goes to its own place, where it was
            // lifted again too, or is lost: its buffers stay.
            let place = Again::index(&source);
            if std::mem::replace(&mut self.from_again, true)
                && let Some(last) = self.lifted.source
                && Again::index(&last) != place
            {
                self.kept_again.swap(&last, &mut self.lifted);
            }
            self.kept_again.swap(&source, &mut self.lifted);
            self.numbers.of(&self.lifted);
            return Ok(());
        }
        let started = std::time::Instant::now();
        let mut words = block.words().iter().copied();
        // The block was entered at another address, at the same place in
        // its page: the lift reads no more of it.
        let lifted = self.lift(source, block.phys, |_| Ok(words.next()), None);
        self.again += 1;
        self.again_ns += started.elapsed().as_nanos() as u64;
        let differs = match lifted {
            Ok(_) => block.differs(&self.lifted, &self.numbers),
            Err(Refused::Stop(stop)) => return Err(stop),
            Err(Refused::Exception(_) | Refused::Moved) => {
                Some("the lift took an exception".into())
            }
        };
        match differs {
            None => {
                self.from_again = true;
                Ok(())
            }
            Some(what) => {
                self.lifted.source = None;
                Err(Stop::Host(format!(
                    "a block lifted again is not the block that was compiled: {what}"
                )))
            }
        }
    }

    /// Leave `block`, whose compiled code left through `exit`, which
    /// `failed` asked for (`Body::leave`).
    #[cold]
    fn leave(
        &mut self,
        block: &Compiled,
        state: &mut State,
        exit: u32,
        failed: Failed,
    ) -> (u32, Option<Halt>) {
        if let Err(stop) = self.lift_again(block) {
            return (0, Some(Halt::Stop(stop)));
        }
        // SAFETY: the code of the run left, and nothing else holds the
        // frame of the CPU.
        let frame = unsafe { block.frame_words(self.run_frame.as_mut_ptr()) };
        // The compiled code put every word of the leave there but the
        // constants.
        for slot in &self.lifted.constants {
            frame[usize::from(*slot)] = self.lifted.frame[usize::from(*slot)];
        }
        self.lifted.leave(state, frame, exit, failed)
    }

    /// Run `block` in the interpreter.
    fn interpret<M: Memory>(
        &mut self,
        block: &mut Compiled,
        state: &mut State,
        memory: &mut M,
        side: &mut Side,
    ) -> (u32, Option<Halt>) {
        if let Some(kept) = &mut block.kept {
            return kept.run(state, memory, side);
        }
        self.interpret_again(block, state, memory, side)
    }

    /// Run `block` in the interpreter from the words of its record.
    fn interpret_again<M: Memory>(
        &mut self,
        block: &Compiled,
        state: &mut State,
        memory: &mut M,
        side: &mut Side,
    ) -> (u32, Option<Halt>) {
        match self.lift_again(block) {
            Ok(()) => self.lifted.run(state, memory, side),
            Err(stop) => (0, Some(Halt::Stop(stop))),
        }
    }
}

impl Parts {
    /// Put a helper call after the operations that the block has so far.
    fn call(&mut self, lowering: &mut Lowering, call: Call) -> Result<(), Stop> {
        let index = narrow(self.calls.len())?;
        self.calls.push(call);
        lowering.effect(Code::Call, 0, 0, 0, 0, index.into());
        Ok(())
    }

    /// Append the pure scalars that `roots` need and the block has not
    /// computed yet: constants and inputs are bound, a pure helper call
    /// becomes a `Call`, and the rest is lowered.
    fn emit(
        &mut self,
        lowering: &mut Lowering,
        graph: &Graph,
        seen: &mut [bool],
        roots: &[ScalarId],
    ) -> Result<(), Stop> {
        let mut scheduled = std::mem::take(&mut self.scheduled);
        scheduled.clear();
        schedule::scalars_into(graph, roots, seen, &mut scheduled);
        let done = self.emit_scheduled(lowering, graph, &scheduled);
        self.scheduled = scheduled;
        done
    }

    fn emit_scheduled(
        &mut self,
        lowering: &mut Lowering,
        graph: &Graph,
        scheduled: &[ScalarId],
    ) -> Result<(), Stop> {
        for &id in scheduled {
            let before = lowering.ops.len();
            match &graph.scalars[id].operation {
                Operation::Constant(value) => lowering.constant(id, *value),
                Operation::Input(register) => {
                    self.inputs.push((lowering.place(id), narrow(*register)?));
                }
                // The event of the effect writes its words.
                Operation::Effect(_) => {}
                // A pure helper call runs at its place among the operations.
                Operation::Call { helper, args } => {
                    if args.len() > CALL_ARGUMENTS {
                        return Err(host("a helper with too many arguments"));
                    }
                    let call = Call {
                        function: helper.0.function,
                        condition: std::ptr::eq(helper.0, &crate::flags::CONDITION),
                        registers: in_registers(graph, helper.0, args),
                        state: None,
                        args: args.iter().map(|arg| lowering.place(*arg)).collect(),
                        results: std::iter::once((lowering.place(id), result_mask(graph, id)))
                            .collect(),
                    };
                    self.call(lowering, call)?;
                }
                _ => lowering.scalar(graph, id),
            }
            if let Some(counts) = &mut self.op_counts {
                counts[id] = lowering.ops.len() - before;
            }
        }
        Ok(())
    }

    /// The operations of the cold path of an exit: what `roots` need that
    /// the block has not computed at this point. They go into a list of
    /// their own, and `seen` is as it was after, so that the block still
    /// computes each of them where it needs one.
    fn emit_cold(
        &mut self,
        lowering: &mut Lowering,
        graph: &Graph,
        seen: &mut [bool],
        roots: &[ScalarId],
    ) -> Result<ColdPath, Stop> {
        let mut scheduled = std::mem::take(&mut self.scheduled);
        scheduled.clear();
        schedule::scalars_into(graph, roots, seen, &mut scheduled);
        // The cold operations go after those of the block, and then into
        // the list of the leaves.
        let main = lowering.ops.len();
        let inputs_from = self.leave_inputs.len();
        let mut done = Ok(());
        for &id in &scheduled {
            match &graph.scalars[id].operation {
                // A constant is in the frame from now on, for both paths.
                Operation::Constant(value) => {
                    lowering.constant(id, *value);
                    continue;
                }
                Operation::Input(register) => match narrow(*register) {
                    Ok(register) => self.leave_inputs.push((lowering.place(id), register)),
                    Err(stop) => done = Err(stop),
                },
                Operation::Effect(_) => {}
                Operation::Call { helper, args } => {
                    if args.len() > CALL_ARGUMENTS {
                        done = Err(host("a helper with too many arguments"));
                    } else {
                        let call = Call {
                            function: helper.0.function,
                            condition: std::ptr::eq(helper.0, &crate::flags::CONDITION),
                            registers: in_registers(graph, helper.0, args),
                            state: None,
                            args: args.iter().map(|arg| lowering.place(*arg)).collect(),
                            results: std::iter::once((lowering.place(id), result_mask(graph, id)))
                                .collect(),
                        };
                        if let Err(stop) = self.call(lowering, call) {
                            done = Err(stop);
                        }
                    }
                }
                _ => lowering.scalar(graph, id),
            }
            if done.is_err() {
                break;
            }
            seen[id] = false;
        }
        let ops_from = self.leave_ops.len();
        self.leave_ops.extend(lowering.ops.drain(main..));
        self.scheduled = scheduled;
        done?;
        Ok((
            narrow(ops_from)?..narrow(self.leave_ops.len())?,
            narrow(inputs_from)?..narrow(self.leave_inputs.len())?,
        ))
    }
}

/// Let the operations whose result of `w` bits needs only the low `w` bits
/// of an operand read a truncated operand of one word whole, so that the
/// truncation, a W register read from its X slot most of the time, is no
/// operation of its own (card S4). The block form masks each result to its
/// type, so the bits above `w` of an operand change nothing: `Add`, `Sub`,
/// `Mul`, `And`, `Or`, `Xor`, and the value that `ShiftLeft` shifts.
fn skip_truncations(graph: &mut Graph) {
    use vmlab_hv_tcg_ir::native::{Binary, Unary};
    // The scalar of one word whose low `width` bits `id` is, at the end of a
    // chain of truncations.
    let source = |graph: &Graph, mut id: ScalarId, width: u16| loop {
        let (value, kept) = match graph.scalars[id].operation {
            Operation::Slice {
                value,
                offset: 0,
                width: kept,
            }
            | Operation::Unary(Unary::Truncate(kept), value) => (value, kept),
            _ => return id,
        };
        if kept < width || !matches!(graph.scalars[value].ty, ScalarType::Bits(1..=64)) {
            return id;
        }
        id = value;
    };
    for id in 0..graph.scalars.len() {
        let ScalarType::Bits(width @ 1..=64) = graph.scalars[id].ty else {
            continue;
        };
        let operation = match graph.scalars[id].operation {
            Operation::Binary(
                operation @ (Binary::Add
                | Binary::Sub
                | Binary::Mul
                | Binary::And
                | Binary::Or
                | Binary::Xor),
                left,
                right,
            ) => Operation::Binary(
                operation,
                source(graph, left, width),
                source(graph, right, width),
            ),
            Operation::Binary(Binary::ShiftLeft, left, right) => {
                Operation::Binary(Binary::ShiftLeft, source(graph, left, width), right)
            }
            _ => continue,
        };
        graph.scalars[id].operation = operation;
    }
}

fn exit_roots(exit: &A64Exit) -> Vec<ScalarId> {
    let mut roots = Vec::new();
    push_exit_roots(exit, &mut roots);
    roots
}

/// `exit_roots`, appended to `roots`.
fn push_exit_roots(exit: &A64Exit, roots: &mut Vec<ScalarId>) {
    roots.extend(exit.writeback.writes.iter().map(|(_, scalar)| *scalar));
    match &exit.next {
        A64Next::Pc(next) | A64Next::Relative(next) => roots.push(*next),
        A64Next::Exception { syndrome, .. } => roots.extend(syndrome),
        A64Next::Trap { .. } => {}
    }
}

/// Static operation counts summed over translations, including retranslations.
#[derive(Debug, Default)]
pub struct BlockCounts {
    pub blocks: u64,
    pub operations: u64,
    pub alignment_operations: u64,
    pub exit_writeback_operations: u64,
    pub ldp_x: u64,
    pub stp_x: u64,
}

impl BlockCounts {
    fn translated(&mut self, block: &BlockOf<A64Exit>, counts: &[usize], operations: usize) {
        let graph = &block.graph;
        let mut normal = vec![false; counts.len()];
        let mut alignment = Vec::new();
        let mut writeback = Vec::new();
        for event in &block.events {
            let (exit, roots) = match event {
                Event::Guard {
                    condition, exit, ..
                } if matches!(
                    block.exits[*exit].next,
                    A64Next::Exception {
                        class: ExceptionClass::Alignment { .. },
                        ..
                    }
                ) =>
                {
                    alignment.push(*condition);
                    self.alignment_operations += 1;
                    (Some(*exit), Vec::new())
                }
                Event::Guard {
                    condition, exit, ..
                } => (Some(*exit), vec![*condition]),
                Event::ReadMemory { address, error, .. } => (Some(*error), vec![*address]),
                Event::WriteMemory {
                    address,
                    value,
                    error,
                    ..
                } => (Some(*error), vec![*address, *value]),
                Event::AtomicMemory {
                    address,
                    operands,
                    error,
                    ..
                } => (Some(*error), vec![*address, operands[0], operands[1]]),
                Event::Call { args, .. } => (None, args.clone()),
                Event::Exit(exit) => (None, exit_roots(&block.exits[*exit])),
                Event::Checkpoint(_) => continue,
            };
            schedule::scalars(graph, &roots, &mut normal);
            if let Some(exit) = exit {
                let payload = &block.exits[exit];
                writeback.extend(payload.writeback.writes.iter().map(|&(_, id)| id));
                if let A64Next::Exception { syndrome, .. } = &payload.next {
                    schedule::scalars(graph, syndrome, &mut normal);
                }
            }
        }
        // Shared dependencies belong to neither exclusive category.
        let alignment_only = schedule::scalars(graph, &alignment, &mut normal.clone());
        let writeback_only = schedule::scalars(graph, &writeback, &mut normal);
        let mut shared = vec![false; counts.len()];
        for &id in &writeback_only {
            shared[id] = true;
        }
        self.alignment_operations += alignment_only
            .iter()
            .filter(|&&id| !shared[id])
            .map(|&id| counts[id] as u64)
            .sum::<u64>();
        for id in alignment_only {
            shared[id] = false;
        }
        self.exit_writeback_operations += writeback_only
            .into_iter()
            .filter(|&id| shared[id])
            .map(|id| counts[id] as u64)
            .sum::<u64>();
        self.blocks += 1;
        self.operations += operations as u64;
    }
}

#[cfg(test)]
fn compile(
    phys: u64,
    context: Context,
    instructions: u32,
    mut block: BlockOf<A64Exit>,
    counts: Option<&mut BlockCounts>,
) -> Result<Body, Stop> {
    let mut translator = Translator::default();
    compile_with(instructions, &mut block, &mut translator, counts)?;
    translator.lifted.source = Some(Source {
        phys,
        context,
        features: crate::Features::SET_3D,
        flags: 0,
    });
    Ok(translator.lifted)
}

/// Lower `block`, which the lifter made, into the form that the interpreter
/// runs and the emitter reads, in `translator.lifted`, with the buffers of
/// `translator` (3e DESIGN.md J11). `block` is pruned in place.
fn compile_with(
    instructions: u32,
    block: &mut BlockOf<A64Exit>,
    translator: &mut Translator,
    counts: Option<&mut BlockCounts>,
) -> Result<(), Stop> {
    skip_truncations(&mut block.graph);
    dce::prune_scalars_with(block, &mut translator.prune);
    let block = &*block;
    let graph = &block.graph;
    let Translator {
        lowering,
        parts,
        seen,
        leave_of,
        roots,
        lifted,
        ..
    } = translator;
    lifted.source = None;
    lowering
        .reset(graph)
        .ok_or_else(|| host("a block with too many slots"))?;
    seen.clear();
    seen.resize(graph.scalars.len(), false);
    parts.clear();
    parts.op_counts = counts.as_ref().map(|_| vec![0; graph.scalars.len()]);
    let mut block_outputs = None;
    let mut terminal = None;
    let mut next_pc = None;
    // The exits that events leave through, by their number in the block.
    leave_of.clear();
    leave_of.resize(block.exits.len(), None);
    for event in &block.events {
        if block_outputs.is_some() {
            return Err(host("an event after the exit of a block"));
        }
        roots.clear();
        let exit = match event {
            Event::Guard {
                condition, exit, ..
            } => {
                roots.push(*condition);
                *exit
            }
            Event::ReadMemory { address, error, .. } => {
                roots.push(*address);
                *error
            }
            Event::WriteMemory {
                address,
                value,
                error,
                ..
            } => {
                roots.extend([*address, *value]);
                *error
            }
            Event::AtomicMemory {
                address,
                operands,
                error,
                ..
            } => {
                roots.extend([*address, operands[0], operands[1]]);
                *error
            }
            // An ordered helper call, after what its arguments need. It
            // leaves through no exit.
            Event::Call {
                helper,
                args,
                results,
            } => {
                if !matches!(helper.0.function, HelperFn::Ordered(_))
                    || args.len() > CALL_ARGUMENTS
                    || results.len() > CALL_RESULTS
                {
                    return Err(host("an ordered call of a helper that is not one"));
                }
                parts.emit(lowering, graph, seen, args)?;
                for result in results {
                    seen[*result] = true;
                }
                let call = Call {
                    function: helper.0.function,
                    condition: false,
                    registers: None,
                    state: state_access(
                        helper.0,
                        args.first().and_then(|arg| graph.literal(*arg)),
                        args.get(1).map(|arg| lowering.place(*arg)),
                    ),
                    args: args.iter().map(|arg| lowering.place(*arg)).collect(),
                    results: results
                        .iter()
                        .map(|result| (lowering.place(*result), result_mask(graph, *result)))
                        .collect(),
                };
                parts.call(lowering, call)?;
                continue;
            }
            Event::Exit(exit) => *exit,
            Event::Checkpoint(_) => return Err(host("an aarch64 block has no checkpoint")),
        };
        let payload = &block.exits[exit];
        let is_end = matches!(event, Event::Exit(_));
        // The side exit of a superblock computes its writeback on the way
        // too: it leaves to the next block as the end does, and compiled
        // code writes its outputs itself (3e DESIGN.md J14).
        let side = !is_end && matches!(payload.next, A64Next::Relative(_));
        // A store of 16 bytes whose value joins two words stores the two
        // words: the join is not computed (card S4).
        let pair = match event {
            Event::WriteMemory {
                value,
                bytes: 16,
                exclusive: false,
                ..
            } => match graph.scalars[*value].operation {
                Operation::Concat {
                    high,
                    low,
                    low_width: 64,
                } if !lowering.place(high).wide && !lowering.place(low).wide => {
                    roots.pop();
                    roots.extend([low, high]);
                    Some((lowering.word(low), lowering.word(high)))
                }
                _ => None,
            },
            _ => None,
        };
        // Only the end computes its writeback on the way: an exit before it
        // computes what it needs when it is taken.
        if is_end || side {
            push_exit_roots(payload, roots);
        }
        // An alignment guard reads the address of its fault from the frame
        // when it fails, before the operations of its leave run: the address
        // is computed before the guard. Its condition does not always read
        // it, as where the low bits of the address are constants and the
        // condition folds (card #1521).
        if let (
            Event::Guard { .. },
            A64Next::Exception {
                class: ExceptionClass::Alignment { .. },
                syndrome,
                ..
            },
        ) = (event, &payload.next)
        {
            roots.extend(syndrome.first());
        }
        parts.emit(lowering, graph, seen, roots)?;
        // The outputs of the exit, into `list`: made only where a list
        // takes them, not for each event of an exit that has its leave.
        let outputs_into = |list: &mut Vec<(u32, Place)>| -> Result<(), Stop> {
            for (register, scalar) in &payload.writeback.writes {
                list.push((narrow(*register)?, lowering.place(*scalar)));
            }
            Ok(())
        };
        if is_end {
            let mut outputs = std::mem::take(&mut lifted.outputs);
            outputs.clear();
            outputs_into(&mut outputs)?;
            match payload.next {
                A64Next::Pc(next) => next_pc = Some((lowering.place(next), false)),
                A64Next::Relative(next) => next_pc = Some((lowering.place(next), true)),
                // The loop runs the last instruction, with the PC at it.
                A64Next::Trap { pc, trap } => terminal = Some((pc, trap)),
                A64Next::Exception { .. } => {
                    return Err(host("a block that ends in the exit of an event"));
                }
            }
            block_outputs = Some(outputs);
            continue;
        }
        let leave = match leave_of[exit] {
            Some(leave) => leave,
            None if side => {
                let A64Next::Relative(distance) = payload.next else {
                    return Err(host("a side exit without its target"));
                };
                let Some(distance) = graph.literal(distance) else {
                    return Err(host("a side exit to a target that is not a constant"));
                };
                let leave = narrow(parts.leaves.len())?;
                let skipped = instructions
                    .checked_sub(payload.completed)
                    .ok_or_else(|| host("a side exit after the end of its block"))?;
                let from = parts.leave_outputs.len();
                outputs_into(&mut parts.leave_outputs)?;
                let outputs = narrow(from)?..narrow(parts.leave_outputs.len())?;
                parts.sides.push(jit::Side {
                    leave,
                    outputs: part(&parts.leave_outputs, &outputs).to_vec(),
                    distance: distance as u64,
                    skipped,
                });
                let (ops, inputs) = (parts.leave_ops.len(), parts.leave_inputs.len());
                let (ops, inputs) = (narrow(ops)?, narrow(inputs)?);
                parts.leaves.push(Leave {
                    ops: ops..ops,
                    inputs: inputs..inputs,
                    outputs,
                    at: distance as u64,
                    completed: payload.completed,
                    address: None,
                    class: ExceptionClass::Undefined,
                    side: true,
                });
                leave_of[exit] = Some(leave);
                leave
            }
            None => {
                let A64Next::Exception {
                    class,
                    syndrome,
                    at,
                } = &payload.next
                else {
                    return Err(host("an event that leaves a block without an exception"));
                };
                let leave = narrow(parts.leaves.len())?;
                let from = parts.leave_outputs.len();
                outputs_into(&mut parts.leave_outputs)?;
                let outputs = narrow(from)?..narrow(parts.leave_outputs.len())?;
                roots.clear();
                push_exit_roots(payload, roots);
                let (ops, inputs) = parts.emit_cold(lowering, graph, seen, roots)?;
                parts.leaves.push(Leave {
                    ops,
                    inputs,
                    outputs,
                    at: *at,
                    completed: payload.completed,
                    address: syndrome.first().map(|scalar| lowering.word(*scalar)),
                    class: *class,
                    side: false,
                });
                leave_of[exit] = Some(leave);
                leave
            }
        };
        let (unprivileged, device) = match parts.leaves[leave as usize].class {
            ExceptionClass::DataAbort {
                unprivileged,
                device,
            } => (unprivileged, device),
            _ => (false, 1),
        };
        if !device.is_power_of_two() || device > 16 {
            return Err(host(
                "an access whose Device alignment is not 1 to 16 bytes",
            ));
        }
        let mode = (if unprivileged { UNPRIVILEGED } else { 0 }) | (device - 1);
        match event {
            Event::Guard {
                condition,
                expected,
                ..
            } => {
                let condition = lowering.word(*condition);
                lowering.effect(
                    Code::Guard,
                    u8::from(*expected),
                    0,
                    condition,
                    0,
                    leave.into(),
                );
            }
            Event::ReadMemory {
                address,
                bytes,
                exclusive,
                result,
                ..
            } => {
                let place = lowering.place(*result);
                let code = match (*bytes, *exclusive, place.wide) {
                    (1, false, false) => Code::Load1,
                    (2, false, false) => Code::Load2,
                    (4, false, false) => Code::Load4,
                    (8, false, false) => Code::Load8,
                    (16, false, true) => Code::LoadPair,
                    _ => Code::Access,
                };
                let address = lowering.word(*address);
                if code == Code::Access {
                    let index = narrow(parts.accesses.len())?;
                    parts.accesses.push(Access16::Read {
                        address,
                        result: place,
                        bytes: *bytes,
                        exclusive: *exclusive,
                        unprivileged,
                        device,
                        exit: leave,
                    });
                    lowering.effect(code, 0, 0, 0, 0, index.into());
                } else {
                    lowering.effect(code, mode, place.slot, address, 0, leave.into());
                }
            }
            Event::WriteMemory {
                address,
                value,
                bytes,
                exclusive,
                result,
                ..
            } => {
                let code = match (*bytes, *exclusive) {
                    (1, false) => Code::Store1,
                    (2, false) => Code::Store2,
                    (4, false) => Code::Store4,
                    (8, false) => Code::Store8,
                    (16, false) => Code::StorePair,
                    (jit::ZERO_BYTES, false) => Code::Zero,
                    _ => Code::Access,
                };
                let at = lowering.word(*address);
                if code == Code::Access {
                    let index = narrow(parts.accesses.len())?;
                    parts.accesses.push(Access16::Write {
                        address: at,
                        value: lowering.place(*value),
                        bytes: *bytes,
                        exclusive: match (exclusive, result) {
                            (false, _) => None,
                            (true, Some(result)) => Some(lowering.word(*result)),
                            (true, None) => {
                                return Err(host("an exclusive store without a result"));
                            }
                        },
                        unprivileged,
                        device,
                        exit: leave,
                    });
                    lowering.effect(code, 0, 0, 0, 0, index.into());
                } else if code == Code::Zero {
                    lowering.effect(code, mode, 0, at, 0, leave.into());
                } else if code == Code::StorePair {
                    // The low word in `b`, the high one in `dst`.
                    let (low, high) = pair.unwrap_or_else(|| {
                        let place = lowering.place(*value);
                        (place.slot, place.slot + 1)
                    });
                    lowering.effect(code, mode, high, at, low, leave.into());
                } else {
                    let value = lowering.word(*value);
                    lowering.effect(code, mode, 0, at, value, leave.into());
                }
            }
            Event::AtomicMemory {
                address,
                operands,
                bytes,
                op,
                result,
                ..
            } => {
                let index = narrow(parts.accesses.len())?;
                parts.accesses.push(Access16::Atomic {
                    address: lowering.word(*address),
                    operands: [lowering.place(operands[0]), lowering.place(operands[1])],
                    result: lowering.place(*result),
                    bytes: *bytes,
                    op: *op,
                    unprivileged,
                    exit: leave,
                });
                lowering.effect(Code::Access, 0, 0, 0, 0, index.into());
            }
            Event::Call { .. } | Event::Exit(_) | Event::Checkpoint(_) => {}
        }
    }
    let Some(outputs) = block_outputs else {
        return Err(host("a block without an exit"));
    };
    if let (Some(counts), Some(op_counts)) = (counts, &parts.op_counts) {
        counts.translated(block, op_counts, lowering.ops.len());
    }
    // The loop reads the words of an operation without a check.
    let words = lowering.frame.len();
    let generics = lowering.generics.len();
    let in_frame = |op: &Op| block::op_in_frame(op, words, generics);
    if !lowering.ops.iter().all(in_frame) || !parts.leave_ops.iter().all(in_frame) {
        return Err(host(
            "an operation of a block names a word outside its frame",
        ));
    }
    // The lists change places with those of the block before, whose memory
    // the next one fills.
    lifted.instructions = instructions;
    std::mem::swap(&mut lifted.ops, &mut lowering.ops);
    std::mem::swap(&mut lifted.generics, &mut lowering.generics);
    std::mem::swap(&mut lifted.frame, &mut lowering.frame);
    std::mem::swap(&mut lifted.constants, &mut lowering.constants);
    std::mem::swap(&mut lifted.accesses, &mut parts.accesses);
    std::mem::swap(&mut lifted.leaves, &mut parts.leaves);
    std::mem::swap(&mut lifted.leave_ops, &mut parts.leave_ops);
    std::mem::swap(&mut lifted.leave_inputs, &mut parts.leave_inputs);
    std::mem::swap(&mut lifted.leave_outputs, &mut parts.leave_outputs);
    std::mem::swap(&mut lifted.sides, &mut parts.sides);
    std::mem::swap(&mut lifted.calls, &mut parts.calls);
    std::mem::swap(&mut lifted.inputs, &mut parts.inputs);
    lifted.outputs = outputs;
    lifted.terminal = terminal;
    lifted.next = next_pc;
    Ok(())
}

fn bits_mask(bytes: u8) -> u128 {
    if bytes >= 16 {
        u128::MAX
    } else {
        (1u128 << (u32::from(bytes) * 8)) - 1
    }
}

// The compiled store tests the same bits of the watch word as the
// interpreter (phase asahi GZ10b).
const _: () = assert!(jit::WATCH_BITS as u32 == vmlab_hv_tcg::WATCHED);

/// The watch word of the page of a TLB entry, for a page that a CPU may
/// write straight.
#[inline(always)]
fn entry_watch(entry: &vmlab_hv_tcg::tlb::Entry) -> Option<&'static AtomicU32> {
    // SAFETY: a non-zero `watch` is the address of the watch word that
    // `Memory::host_page` handed out, which lives as long as the mapping of
    // the entry: the entry is dropped before the memory names another.
    (entry.watch != 0).then(|| unsafe { &*(entry.watch as *const AtomicU32) })
}

/// Read `N` bytes, 1 to 8, of guest RAM at the host address `at`, as a
/// little-endian word. An access at its own alignment is one host access, so
/// that another CPU never sees half of it (single-copy atomicity).
///
/// # Safety
/// The `N` bytes at `at` are inside a live mapping of guest RAM.
#[inline(always)]
unsafe fn host_load<const N: usize>(at: usize) -> u64 {
    // SAFETY: the caller's promise. Other threads (devices, CPUs) can write
    // the same RAM, so an aligned access is volatile, as vm-memory's are.
    unsafe {
        if at.is_multiple_of(N) {
            match N {
                1 => u64::from(std::ptr::read_volatile(at as *const u8)),
                2 => u64::from(u16::from_le(std::ptr::read_volatile(at as *const u16))),
                4 => u64::from(u32::from_le(std::ptr::read_volatile(at as *const u32))),
                _ => u64::from_le(std::ptr::read_volatile(at as *const u64)),
            }
        } else {
            let mut bytes = [0u8; 8];
            std::ptr::copy_nonoverlapping(at as *const u8, bytes.as_mut_ptr(), N);
            u64::from_le_bytes(bytes)
        }
    }
}

/// Write the low `N` bytes, 1 to 8, of `value` into guest RAM at the host
/// address `at`, as `host_load` reads.
///
/// # Safety
/// The `N` bytes at `at` are inside a live, writable mapping of guest RAM.
#[inline(always)]
unsafe fn host_store<const N: usize>(at: usize, value: u64) {
    // SAFETY: the caller's promise, as in `host_load`.
    unsafe {
        if at.is_multiple_of(N) {
            match N {
                1 => std::ptr::write_volatile(at as *mut u8, value as u8),
                2 => std::ptr::write_volatile(at as *mut u16, (value as u16).to_le()),
                4 => std::ptr::write_volatile(at as *mut u32, (value as u32).to_le()),
                _ => std::ptr::write_volatile(at as *mut u64, value.to_le()),
            }
        } else {
            std::ptr::copy_nonoverlapping(value.to_le_bytes().as_ptr(), at as *mut u8, N);
        }
    }
}

/// A load of `N` bytes, 1 to 8, into one word.
#[inline(always)]
fn load<M: Memory, const N: usize>(
    op: &Op,
    frame: &mut [u64],
    memory: &mut M,
    side: &mut Side,
) -> Result<(), (u32, Failed)> {
    // SAFETY: `compile` checked the words of every operation.
    let at = unsafe { block::word(frame, usize::from(op.a)) };
    let user = side.user || op.aux & UNPRIVILEGED != 0;
    let need = side.mmu.need(Kind::Read, user);
    // The address has the alignment that Device memory asks for, or the page
    // is not Device memory (card S4).
    let aligned =
        |flags: u8| flags & mmu::flag::DEVICE == 0 || at & u64::from(op.aux & DEVICE_MASK) == 0;
    // The common case: the TLB holds the page with the permission and its
    // host address, and nothing keeps the accesses.
    if side.log.is_none() {
        if let Some(entry) = side.mmu.reach_host(memory, at, N as u64, Kind::Read, user)
            && aligned(entry.flags as u8)
        {
            // SAFETY: `reach_host` found the access inside the page, whose
            // host mapping lives while the memory names it (`sync_memory`).
            let value = unsafe { host_load::<N>(entry.host + (at & 0xfff) as usize) };
            // SAFETY: as above.
            unsafe { block::set_word(frame, usize::from(op.dst), value) };
            if side.mmu.fast().is_some() {
                side.fill_fast(at, &entry, false, user);
            }
            return Ok(());
        }
        // A page that the memory serves itself. A read that fails has
        // changed nothing, and the general path reads again to say why.
        if let Some((phys, flags)) = side.mmu.hit(at, N as u64, need)
            && aligned(flags)
        {
            let mut bytes = [0u8; 8];
            if side.read_phys(memory, phys, &mut bytes[..N]).is_ok() {
                // SAFETY: as above.
                unsafe { block::set_word(frame, usize::from(op.dst), u64::from_le_bytes(bytes)) };
                return Ok(());
            }
        }
    }
    let exit = op.imm as u32;
    device_faults(side, memory, at, op.aux, Kind::Read).map_err(|failed| (exit, failed))?;
    match side.load(memory, at, N as u8, false, user) {
        Ok(value) => {
            frame[usize::from(op.dst)] = value as u64;
            if side.mmu.fast().is_some() {
                side.fill_fast_after(at, N as u64, Kind::Read, user);
            }
            Ok(())
        }
        Err(fault) => Err((exit, Failed::Access(fault, false))),
    }
}

/// The alignment fault that Device memory asks for of an access at `va`
/// whose `Op::aux` is `aux`, in a block lifted without `Context::strict`
/// (card S4): where the address is not a multiple of that alignment and
/// the page of its first byte is Device memory. It comes after the faults
/// of the walk for the page and before its permissions, as the alignment
/// guard of a strict block has it (`Side::unaligned_faults`).
#[inline(always)]
fn device_faults<M: Memory>(
    side: &mut Side,
    memory: &mut M,
    va: u64,
    aux: u8,
    kind: Kind,
) -> Result<(), Failed> {
    let mask = aux & DEVICE_MASK;
    let user = side.user || aux & UNPRIVILEGED != 0;
    if va & u64::from(mask) == 0 || !side.unaligned_faults(memory, va, kind, mask + 1, user) {
        return Ok(());
    }
    let (fault, address) = side.alignment_fault(memory, va, kind, user, mask + 1);
    let fault = Fault::Abort(fault, address);
    Err(Failed::Access(fault, kind == Kind::Write))
}

/// A load of 16 bytes into two words, `dst` and the one after it: one TLB
/// hit and two accesses of 8 bytes where the bytes are in one page. Two
/// registers of a pair are two accesses of their own for the architecture,
/// and the memory splits a load of 16 bytes from a device that way too.
#[inline(always)]
fn load_pair<M: Memory>(
    op: &Op,
    frame: &mut [u64],
    memory: &mut M,
    side: &mut Side,
) -> Result<(), (u32, Failed)> {
    // SAFETY: `compile` checked the words of every operation, and two words
    // from `dst` for this one.
    let at = unsafe { block::word(frame, usize::from(op.a)) };
    let exit = op.imm as u32;
    let user = side.user || op.aux & UNPRIVILEGED != 0;
    if side.log.is_none()
        && let Some(entry) = side.mmu.reach_host(memory, at, 16, Kind::Read, user)
        && (entry.flags as u8 & mmu::flag::DEVICE == 0 || at & u64::from(op.aux & DEVICE_MASK) == 0)
    {
        let host = entry.host + (at & 0xfff) as usize;
        // SAFETY: `reach_host` found the 16 bytes inside the page, whose host
        // mapping lives while the memory names it (`sync_memory`), and the
        // words are checked as above.
        unsafe {
            let (low, high) = (host_load::<8>(host), host_load::<8>(host + 8));
            block::set_word(frame, usize::from(op.dst), low);
            block::set_word(frame, usize::from(op.dst) + 1, high);
        }
        // Compiled code makes the pair inline from now on (3e J6).
        if side.mmu.fast().is_some() {
            side.fill_fast(at, &entry, false, user);
        }
        return Ok(());
    }
    if side.log.is_none()
        && let Some((phys, flags)) = side.mmu.hit(at, 16, side.mmu.need(Kind::Read, user))
        && (flags & mmu::flag::DEVICE == 0 || at & u64::from(op.aux & DEVICE_MASK) == 0)
    {
        let (mut low, mut high) = ([0u8; 8], [0u8; 8]);
        if memory.read(phys, &mut low).is_ok() {
            // The first half is read. A load of the 16 bytes reads it the
            // same way and fails the same way at the second.
            memory
                .read(phys + 8, &mut high)
                .map_err(|error| (exit, Failed::Access(Fault::memory(error, at), false)))?;
            // SAFETY: as above.
            unsafe {
                block::set_word(frame, usize::from(op.dst), u64::from_le_bytes(low));
                block::set_word(frame, usize::from(op.dst) + 1, u64::from_le_bytes(high));
            }
            // Compiled code makes the pair inline from now on (3e J6).
            if side.mmu.fast().is_some() {
                side.fill_fast_after(at, 16, Kind::Read, user);
            }
            return Ok(());
        }
    }
    device_faults(side, memory, at, op.aux, Kind::Read).map_err(|failed| (exit, failed))?;
    match side.load(memory, at, 16, false, user) {
        Ok(value) => {
            frame[usize::from(op.dst)] = value as u64;
            frame[usize::from(op.dst) + 1] = (value >> 64) as u64;
            if side.mmu.fast().is_some() {
                side.fill_fast_after(at, 16, Kind::Read, user);
            }
            Ok(())
        }
        Err(fault) => Err((exit, Failed::Access(fault, false))),
    }
}

/// A store of 16 bytes from two words, the low one in `b` and the high one
/// in `dst`, as `load_pair` loads them.
#[inline(always)]
fn store_pair<M: Memory>(
    op: &Op,
    frame: &[u64],
    memory: &mut M,
    side: &mut Side,
    single: bool,
) -> Result<(), (u32, Failed)> {
    // SAFETY: `compile` checked the words of every operation.
    let (at, low, high) = unsafe {
        (
            block::word(frame, usize::from(op.a)),
            block::word(frame, usize::from(op.b)),
            block::word(frame, usize::from(op.dst)),
        )
    };
    let exit = op.imm as u32;
    let user = side.user || op.aux & UNPRIVILEGED != 0;
    // As `store` makes a store straight.
    if side.log.is_none()
        && let Some(entry) = side.mmu.reach_host(memory, at, 16, Kind::Write, user)
        && (entry.flags as u8 & mmu::flag::DEVICE == 0 || at & u64::from(op.aux & DEVICE_MASK) == 0)
        && let Some(watch) = entry_watch(&entry)
        && !side.holds_code(entry.phys)
        && watch.load(Ordering::Relaxed) & vmlab_hv_tcg::WATCHED == 0
    {
        let offset = at & 0xfff;
        let host = entry.host + offset as usize;
        // SAFETY: `reach_host` found the 16 bytes inside the page, whose host
        // mapping lives while the memory names it, and the page has a watch
        // word, so it is writable.
        unsafe {
            host_store::<8>(host, low);
            host_store::<8>(host + 8, high);
        }
        compiler_fence(Ordering::SeqCst);
        if watch.load(Ordering::Relaxed) & vmlab_hv_tcg::WATCHED != 0 {
            side.wrote_watched(memory, entry.phys | offset, 16);
            side.tell_code(memory);
        } else if side.mmu.fast().is_some() {
            side.fill_fast(at, &entry, true, user);
        }
        return Ok(());
    }
    if side.exclusive.is_none()
        && side.log.is_none()
        && let Some((phys, flags)) = side.mmu.hit(at, 16, side.mmu.need(Kind::Write, user))
        && (flags & mmu::flag::DEVICE == 0 || at & u64::from(op.aux & DEVICE_MASK) == 0)
        && !side.hits_code(memory, phys)
        && memory.write(phys, &low.to_le_bytes()).is_ok()
    {
        // The first half is written, as a store of the 16 bytes writes it
        // first and fails the same way at the second.
        side.own_writes += 1;
        memory
            .write(phys + 8, &high.to_le_bytes())
            .map_err(|error| (exit, Failed::Access(Fault::memory(error, at), true)))?;
        side.own_writes += 1;
        // Translated code of another CPU can be in the page.
        side.tell_code(memory);
        // Compiled code makes the pair inline from now on (3e J6).
        if side.mmu.fast().is_some() {
            side.fill_fast_after(at, 16, Kind::Write, user);
        }
        return Ok(());
    }
    device_faults(side, memory, at, op.aux, Kind::Write).map_err(|failed| (exit, failed))?;
    let value = u128::from(low) | u128::from(high) << 64;
    side.store(memory, at, 16, value, user, single)
        .map_err(|refused| (exit, Failed::store(refused)))?;
    if side.mmu.fast().is_some() {
        side.fill_fast_after(at, 16, Kind::Write, user);
    }
    Ok(())
}

/// `DC ZVA` in a block (card #3123): the zeroed block of the address in
/// `a`.
#[inline(never)]
fn zero_block<M: Memory>(
    op: &Op,
    frame: &[u64],
    memory: &mut M,
    side: &mut Side,
    single: bool,
) -> Result<(), (u32, Failed)> {
    let at = frame[usize::from(op.a)];
    let user = side.user;
    side.zero(memory, at, user, single)
        .map_err(|refused| (op.imm as u32, Failed::store(refused)))?;
    // Compiled code clears the next block of the page inline.
    side.fill_fast_after(at & !(ZERO_BLOCK as u64 - 1), 8, Kind::Write, user);
    Ok(())
}

// The block of `Code::Zero` is that of `DC ZVA`.
const _: () = assert!(jit::ZERO_BYTES as usize == ZERO_BLOCK);

/// The accesses that the log keeps of a zeroed block, by its address.
fn zero_accesses(address: u64) -> impl Iterator<Item = Access> {
    let base = address & !(ZERO_BLOCK as u64 - 1);
    (0..ZERO_BLOCK as u64 / 16).map(move |part| Access {
        address: base + 16 * part,
        bytes: 16,
        value: 0,
        write: true,
    })
}

/// A store of the low `N` bytes, 1 to 8, of one word.
#[inline(always)]
fn store<M: Memory, const N: usize>(
    op: &Op,
    frame: &[u64],
    memory: &mut M,
    side: &mut Side,
    single: bool,
) -> Result<(), (u32, Failed)> {
    // SAFETY: `compile` checked the words of every operation.
    let (at, value) = unsafe {
        (
            block::word(frame, usize::from(op.a)),
            block::word(frame, usize::from(op.b)),
        )
    };
    let exit = op.imm as u32;
    let user = side.user || op.aux & UNPRIVILEGED != 0;
    let need = side.mmu.need(Kind::Write, user);
    // The common case: the TLB holds the page with the permission, the page
    // holds no translated code, and nothing keeps the accesses.
    let aligned =
        |flags: u8| flags & mmu::flag::DEVICE == 0 || at & u64::from(op.aux & DEVICE_MASK) == 0;
    if side.log.is_none() {
        // RAM that the host reaches straight, which no CPU holds code of:
        // the store needs no stamp (card S3), and an exclusive mark nothing
        // to carry over it. The set of the pages is asked and not its filter
        // alone (macos-m1 card #3218): a page that shares a bit with a page
        // of code would go on to the memory below, which fills no entry, and
        // each of its stores would miss the fast TLB.
        if let Some(entry) = side.mmu.reach_host(memory, at, N as u64, Kind::Write, user)
            && aligned(entry.flags as u8)
            && let Some(watch) = entry_watch(&entry)
            && !side.holds_code(entry.phys)
            && watch.load(Ordering::Relaxed) & vmlab_hv_tcg::WATCHED == 0
        {
            let offset = at & 0xfff;
            // SAFETY: `reach_host` found the access inside the page, whose
            // host mapping lives while the memory names it, and the page
            // has a watch word, so it is writable.
            unsafe { host_store::<N>(entry.host + offset as usize, value) };
            // A CPU that started to translate code of the page while the
            // store was made: the store moves its stamp (the argument is at
            // `Memory::watch_code` of `GuestBus`).
            compiler_fence(Ordering::SeqCst);
            if watch.load(Ordering::Relaxed) & vmlab_hv_tcg::WATCHED != 0 {
                side.wrote_watched(memory, entry.phys | offset, N);
                side.tell_code(memory);
            } else if side.mmu.fast().is_some() {
                side.fill_fast(at, &entry, true, user);
            }
            return Ok(());
        }
        // A page that the memory serves itself, which stamps the write: an
        // exclusive mark is carried by the general path. A write that fails
        // has changed nothing, and the general path writes again to say why.
        if side.exclusive.is_none()
            && let Some((phys, flags)) = side.mmu.hit(at, N as u64, need)
            && aligned(flags)
            && !side.hits_code(memory, phys)
            && side
                .write_phys(memory, phys, &value.to_le_bytes()[..N])
                .is_ok()
        {
            side.own_writes += 1;
            // Translated code of another CPU can be in the page.
            side.tell_code(memory);
            return Ok(());
        }
    }
    device_faults(side, memory, at, op.aux, Kind::Write).map_err(|failed| (exit, failed))?;
    let value = u128::from(value) & bits_mask(N as u8);
    side.store(memory, at, N as u8, value, user, single)
        .map_err(|refused| (exit, Failed::store(refused)))?;
    if side.mmu.fast().is_some() {
        side.fill_fast_after(at, N as u64, Kind::Write, user);
    }
    Ok(())
}

impl Access16 {
    /// The atomic as compiled code makes it inline (card #3217), for one that
    /// the host has a locked instruction for.
    fn inline_atomic(&self) -> Option<jit::Atomic> {
        let Self::Atomic {
            address,
            operands: [operand, expected],
            result,
            bytes,
            op,
            unprivileged,
            ..
        } = *self
        else {
            return None;
        };
        if bytes > 8 || operand.wide || expected.wide || result.wide {
            return None;
        }
        use vmlab_hv_tcg::Rmw;
        let op = match crate::lift::atomic::rmw(op, 0) {
            Rmw::Add => jit::AtomicOp::Add,
            Rmw::Clear => jit::AtomicOp::Clear,
            Rmw::Xor => jit::AtomicOp::Xor,
            Rmw::Set => jit::AtomicOp::Set,
            Rmw::Swap => jit::AtomicOp::Swap,
            Rmw::Compare { .. } => jit::AtomicOp::Compare,
            Rmw::SignedMax | Rmw::SignedMin | Rmw::UnsignedMax | Rmw::UnsignedMin => return None,
        };
        Some(jit::Atomic {
            op,
            bytes,
            user: unprivileged,
            address,
            operand: operand.slot,
            expected: expected.slot,
            result: result.slot,
        })
    }

    /// What an atomic that ran did, from the words of its frame: its address,
    /// its size, the old value and the new one where it wrote.
    fn atomic_done(&self, frame: &[u64]) -> Option<(u64, u8, u128, Option<u128>)> {
        let Self::Atomic {
            address,
            operands,
            result,
            bytes,
            op,
            ..
        } = *self
        else {
            return None;
        };
        let mask = bits_mask(bytes);
        let old = result.read(frame) & mask;
        let rmw = crate::lift::atomic::rmw(op, operands[1].read(frame) & mask);
        let new = rmw.apply(old, operands[0].read(frame) & mask, usize::from(bytes));
        Some((frame[usize::from(address)], bytes, old, new))
    }
}

impl Body {
    /// Make one effect. The error: the exit to leave through, and why.
    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    fn effect<M: Memory>(
        op: &Op,
        frame: &mut [u64],
        accesses: &[Access16],
        calls: &[Call],
        leaves: &[Leave],
        state: &mut State,
        memory: &mut M,
        side: &mut Side,
        single: bool,
    ) -> Result<(), (u32, Failed)> {
        match op.code {
            Code::Guard => {
                // SAFETY: `compile` checked the words of every operation.
                if (unsafe { block::word(frame, usize::from(op.a)) } != 0) != (op.aux != 0) {
                    let leave = &leaves[op.imm as usize];
                    let guarded = (leave.class, leave.address);
                    return Self::guard(op.imm as u32, guarded, frame, memory, side);
                }
                Ok(())
            }
            Code::Load1 => load::<M, 1>(op, frame, memory, side),
            Code::Load2 => load::<M, 2>(op, frame, memory, side),
            Code::Load4 => load::<M, 4>(op, frame, memory, side),
            Code::Load8 => load::<M, 8>(op, frame, memory, side),
            Code::Store1 => store::<M, 1>(op, frame, memory, side, single),
            Code::Store2 => store::<M, 2>(op, frame, memory, side, single),
            Code::Store4 => store::<M, 4>(op, frame, memory, side, single),
            Code::Store8 => store::<M, 8>(op, frame, memory, side, single),
            Code::LoadPair => load_pair(op, frame, memory, side),
            Code::StorePair => store_pair(op, frame, memory, side, single),
            Code::Zero => zero_block(op, frame, memory, side, single),
            Code::Access => Self::access(accesses[op.imm as usize], frame, memory, side, single),
            Code::Call => {
                Self::call(&calls[op.imm as usize], frame, state);
                Ok(())
            }
            // `block::step` runs every other code.
            _ => Ok(()),
        }
    }

    /// A guard whose condition does not hold. An alignment guard leaves the
    /// block only where the access faults for its alignment. `class` and
    /// `address`: those of the leave.
    #[cold]
    fn guard<M: Memory>(
        exit: u32,
        (class, address): (ExceptionClass, Option<Slot>),
        frame: &[u64],
        memory: &mut M,
        side: &mut Side,
    ) -> Result<(), (u32, Failed)> {
        let ExceptionClass::Alignment {
            write,
            always,
            device,
            unprivileged,
        } = class
        else {
            return Err((exit, Failed::Guard));
        };
        let address = address.map_or(0, |slot| frame[usize::from(slot)]);
        let kind = if write { Kind::Write } else { Kind::Read };
        let user = side.user || unprivileged;
        if always || side.unaligned_faults(memory, address, kind, device, user) {
            // An alignment that the access asks whatever the memory is, as
            // an exclusive or an ordered one, is of stage 1 always.
            let (fault, address) = if always {
                (mmu::Fault::ALIGNMENT, address)
            } else {
                side.alignment_fault(memory, address, kind, user, device)
            };
            return Err((exit, Failed::Access(Fault::Abort(fault, address), write)));
        }
        Ok(())
    }

    #[inline(never)]
    fn call(call: &Call, frame: &mut [u64], state: &mut State) {
        let mut args = [0u128; CALL_ARGUMENTS];
        for (arg, place) in args.iter_mut().zip(&call.args) {
            *arg = place.read(frame);
        }
        let args = &args[..call.args.len()];
        match call.function {
            HelperFn::Pure(function) => {
                let (place, mask) = call.results[0];
                place.write(frame, function(args) & mask);
            }
            // An ordered helper sees the state as it was at the entry of the
            // block for every register slot: the slots are written back at
            // the exit. What it may touch is the state that is not in a slot.
            HelperFn::Ordered(function) => {
                let mut results = [0u128; CALL_ARGUMENTS];
                let count = call.results.len().min(CALL_ARGUMENTS);
                function(&mut *state, args, &mut results[..count]);
                for ((place, mask), result) in call.results.iter().zip(results) {
                    place.write(frame, result & mask);
                }
            }
        }
    }

    /// A load or a store of 16 bytes, or an exclusive one.
    #[inline(never)]
    fn access<M: Memory>(
        access: Access16,
        frame: &mut [u64],
        memory: &mut M,
        side: &mut Side,
        single: bool,
    ) -> Result<(), (u32, Failed)> {
        match access {
            Access16::Read {
                address,
                result,
                bytes,
                exclusive,
                unprivileged,
                device,
                exit,
            } => {
                let at = frame[usize::from(address)];
                let user = side.user || unprivileged;
                device_faults(side, memory, at, device - 1, Kind::Read)
                    .map_err(|failed| (exit, failed))?;
                match side.load(memory, at, bytes, exclusive, user) {
                    Ok(value) => result.write(frame, value),
                    Err(fault) => return Err((exit, Failed::Access(fault, false))),
                }
            }
            Access16::Write {
                address,
                value,
                bytes,
                exclusive,
                unprivileged,
                device,
                exit,
            } => {
                let at = frame[usize::from(address)];
                let value = value.read(frame) & bits_mask(bytes);
                let user = side.user || unprivileged;
                device_faults(side, memory, at, device - 1, Kind::Write)
                    .map_err(|failed| (exit, failed))?;
                match exclusive {
                    None => side
                        .store(memory, at, bytes, value, user, single)
                        .map_err(|refused| (exit, Failed::store(refused)))?,
                    Some(result) => {
                        let (wrote, succeeded) = side
                            .store_exclusive(memory, at, bytes, value, user, single)
                            .map_err(|refused| (exit, Failed::store(refused)))?;
                        if let Some(outcomes) = &mut side.outcomes {
                            outcomes.push((wrote, succeeded));
                        }
                        frame[usize::from(result)] = u64::from(!succeeded);
                    }
                }
            }
            Access16::Atomic {
                address,
                operands,
                result,
                bytes,
                op,
                unprivileged,
                exit,
            } => {
                let at = frame[usize::from(address)];
                let mask = bits_mask(bytes);
                let rmw = crate::lift::atomic::rmw(op, operands[1].read(frame) & mask);
                let operand = operands[0].read(frame) & mask;
                let user = side.user || unprivileged;
                let old = side
                    .atomic(memory, at, bytes, rmw, operand, user, single)
                    .map_err(|refused| (exit, Failed::store(refused)))?;
                result.write(frame, old);
                // Compiled code makes the next one in the page inline.
                side.fill_fast_after(at, bytes.into(), Kind::Write, user);
            }
        }
        Ok(())
    }

    /// Leave through `exit`, which `failed` asked for: the registers as they
    /// were before the instruction that could not complete.
    /// `frame`: the frame that the block ran in, with its constants.
    #[cold]
    fn leave(
        &self,
        state: &mut State,
        frame: &mut [u64],
        exit: u32,
        failed: Failed,
    ) -> (u32, Option<Halt>) {
        // No operation of a block writes the PC: it is the entry still.
        let entry = state.pc();
        let leave = &self.leaves[exit as usize];
        for (place, register) in part(&self.leave_inputs, &leave.inputs) {
            place.write(frame, state.slots[*register as usize]);
        }
        for op in part(&self.leave_ops, &leave.ops) {
            if op.code == Code::Call {
                Self::call(&self.calls[op.imm as usize], frame, state);
            // SAFETY: `compile` checked the operations of every exit as it
            // checked those of the block.
            } else if !unsafe { block::step_unchecked(op, frame, &self.generics) } {
                return (
                    0,
                    Some(Halt::Stop(host(
                        "an arithmetic operation outside its domain",
                    ))),
                );
            }
        }
        for (register, place) in part(&self.leave_outputs, &leave.outputs) {
            state.slots[*register as usize] = place.read(frame);
        }
        state.set_pc(entry.wrapping_add(leave.at));
        let halt = match failed {
            Failed::Retry => Halt::Retry,
            Failed::Guard if leave.side => Halt::Branch,
            Failed::Guard if matches!(leave.class, ExceptionClass::PointerAuth(_)) => {
                let ExceptionClass::PointerAuth(iss) = leave.class else {
                    unreachable!()
                };
                Halt::Raise(Exception::PointerAuth(iss))
            }
            Failed::Guard => Halt::Stop(host("a guard that names no exception")),
            Failed::Access(Fault::Abort(fault, address), write) => {
                Halt::Raise(Exception::of_data_fault(fault, write, false, address))
            }
            Failed::Access(Fault::Host(message), _) => Halt::Stop(Stop::Host(message)),
        };
        (leave.completed, Some(halt))
    }

    /// Run the block. The count of instructions that completed, and why the
    /// block left before its end when it did.
    #[inline]
    fn run<M: Memory>(
        &mut self,
        state: &mut State,
        memory: &mut M,
        side: &mut Side,
    ) -> (u32, Option<Halt>) {
        let ended = self.run_ops(state, memory, side);
        self.end_run(state, ended)
    }

    /// What `run` gives for how `run_ops` ended.
    #[inline(always)]
    fn end_run(
        &mut self,
        state: &mut State,
        ended: Result<(), Option<(u32, Failed)>>,
    ) -> (u32, Option<Halt>) {
        match ended {
            Ok(()) => {
                // No operation of a block writes the PC: it is the entry
                // still. It is read here and not before the operations,
                // which keeps a register free in their loop.
                let entry = state.pc();
                for (register, place) in &self.outputs {
                    state.slots[*register as usize] = place.read(&self.frame);
                }
                if let Some((place, relative)) = &self.next {
                    let value = place.read(&self.frame) as u64;
                    state.set_pc(if *relative {
                        entry.wrapping_add(value)
                    } else {
                        value
                    });
                }
                // The loop runs the last instruction with the PC at it.
                if let Some((distance, _)) = self.terminal {
                    state.set_pc(entry.wrapping_add(distance));
                }
                (self.instructions, None)
            }
            Err(Some((exit, failed))) => {
                let mut frame = std::mem::take(&mut self.frame);
                let left = self.leave(state, &mut frame, exit, failed);
                self.frame = frame;
                left
            }
            Err(None) => (
                0,
                Some(Halt::Stop(host(
                    "an arithmetic operation outside its domain",
                ))),
            ),
        }
    }

    /// The operations of the block in the interpreter. The error: the exit
    /// that an effect left through and why, or none for an arithmetic
    /// operation outside its domain.
    #[inline(always)]
    fn run_ops<M: Memory>(
        &mut self,
        state: &mut State,
        memory: &mut M,
        side: &mut Side,
    ) -> Result<(), Option<(u32, Failed)>> {
        for (place, register) in &self.inputs {
            place.write(&mut self.frame, state.slots[*register as usize]);
        }
        // A block of one instruction makes its stores also into a page of
        // translated code, and the loop starts a new epoch after it.
        let single = self.instructions == 1;
        side.user = state.context.el == 0;
        let mut failed = None;
        for op in &self.ops {
            if (op.code as u8) < FIRST_EFFECT {
                // SAFETY: `compile` checked every operation against the
                // frame and the generic operations of the block, and
                // neither changes size after it.
                if !unsafe { block::step_unchecked(op, &mut self.frame, &self.generics) } {
                    return Err(None);
                }
                continue;
            }
            let done = Self::effect(
                op,
                &mut self.frame,
                &self.accesses,
                &self.calls,
                &self.leaves,
                state,
                memory,
                side,
                single,
            );
            if let Err(failure) = done {
                failed = Some(failure);
                break;
            }
        }
        match failed {
            Some(failure) => Err(Some(failure)),
            None => Ok(()),
        }
    }
}

/// What the thunk of compiled code reaches: the CPU around the blocks that
/// run. The block of an operation is the one that its head named in the
/// context (3e DESIGN.md H5): a chained run passes through many. Its
/// layout is that of C with the fields of `EnvHead` first, for the functions
/// that are not generic over the memory (H12).
#[repr(C)]
struct Env<'a, M> {
    state: *mut State,
    /// The frame of the CPU, which every block of the run works in.
    frame: *mut u64,
    memory: &'a mut M,
    side: &'a mut Side,
    /// The context of the run, whose budget the thunk spends.
    context: *mut jit::Context,
    /// The inlined loads and stores that missed the fast TLB.
    misses: u64,
    /// Why the block left, when an effect did not complete.
    failed: Option<(u32, Failed)>,
    stop: Option<Stop>,
    /// The replay of K3, when the block is checked: its loads and stores
    /// are served from it and not made.
    replay: Option<&'a mut Replay>,
    /// What a miss of the jump cache looks in (`jit::JUMP`, card J10), when
    /// the run serves them.
    lookup: Option<JumpLookup>,
    /// The misses that it served with code.
    served: u64,
    /// The last instructions of blocks that the thunk ran (card T3-D2), by
    /// `terminal_kind`: those after which the run went on, and those after
    /// which it left with `TRAPPED`. The clears and the changes of the
    /// address space of the jump cache that it made then.
    terminals: [u64; TERMINAL_KINDS],
    trapped: [u64; TERMINAL_KINDS],
    clears: u64,
    spaces: u64,
    /// `JitCounts::terminal_epoch` of this run.
    epoch_left: u64,
    /// The JIT that runs the code.
    jit: *const jit::Jit,
}

impl<M> Env<'_, M> {
    /// Before compiled code goes on after a wait: parts of the region that
    /// the CPUs share were dropped during it, so nothing may go on through an
    /// entry of the jump cache from before (`Side::keep_part`).
    ///
    /// # Safety
    /// The code of the run waits in the thunk.
    #[inline(always)]
    unsafe fn came_back(&mut self) {
        if self.side.parts_gone {
            self.side.parts_gone = false;
            self.clears += 1;
            // The links into those parts are cut, and the CPU can have read a
            // jump ahead before that.
            jit::serialize();
            // SAFETY: the JIT lives while its code runs, and only its cells
            // are touched. The context is that of the run, which compiled code
            // does not hold while it calls.
            unsafe {
                (*self.jit).clear_jumps_shared();
                shared::forget_parts(self.lookup, &*self.jit);
                (*self.jit).tag_context(self.context);
            }
        }
    }
}

/// The first fields of every `Env`, for `pure_call` and `ordered_call`.
#[repr(C)]
struct EnvHead {
    state: *mut State,
    frame: *mut u64,
}

const _: () = {
    assert!(std::mem::offset_of!(Env<'static, ()>, state) == std::mem::offset_of!(EnvHead, state));
    assert!(std::mem::offset_of!(Env<'static, ()>, frame) == std::mem::offset_of!(EnvHead, frame));
};

/// What a run of compiled code serves a miss of the jump cache from (card
/// J10): the blocks of the CPU, the epoch and the count of changes of the
/// MMU of when the run started, the JIT that runs the code, and the runs of
/// each block that K3 checks.
#[derive(Clone, Copy)]
struct JumpLookup {
    blocks: *mut Cache,
    /// The store that the CPU shares with the others in place of `blocks`
    /// (macos-m1 card #3145), or null.
    shared: *const Member,
    jit: *const jit::Jit,
    epoch: u64,
    changes: u64,
    check: u32,
    /// What the thunk runs the last instruction of a block with (card
    /// T3-D2), when the run serves those.
    terminal: Option<Terminal>,
}

/// What the thunk needs of the CPU to run the last instruction of a block
/// as the loop runs it, and to go on to the next block as the loop would
/// (card T3-D2, `serve_terminal`).
#[derive(Clone, Copy)]
struct Terminal {
    /// The write generation of the memory and `Memory::own_generation` at
    /// the last `Cpu::settle`, which no run moves: an exception and an
    /// exception return settle, and the thunk runs them only where that
    /// would start no new epoch.
    generation: u64,
    own_generation: u64,
    /// `Memory::code_ends` at that settle (card #1284).
    code_ends: u64,
    /// The system counter, and the interrupt lines: those of a machine,
    /// else the levels that the owner set before the run.
    clock: Clock,
    lines: *const Lines,
    irq: bool,
    fiq: bool,
    /// `Cpu::exceptions`, `Cpu::taken` and `Chaining::seen`, which the
    /// thunk moves as the loop would. Nothing else touches them while the
    /// code runs.
    exceptions: *mut u64,
    taken: *mut Option<Taken>,
    seen: *mut u64,
    /// `Cpu::hooks`, which nothing changes while the code runs.
    hooks: *const Hooks,
}

/// The kinds of the last instruction of a block that the loop ends itself
/// (H5c), for the counts of card T3-D2: the index of `terminal_kind`.
pub const TERMINAL_KINDS: usize = 16;

/// The name of each kind of `terminal_kind`, for the debug log.
pub const TERMINAL_KIND_NAMES: [&str; TERMINAL_KINDS] = [
    "MSR TTBR0_EL1",
    "MSR TTBR1_EL1",
    "MSR other",
    "MRS",
    "ERET",
    "SVC",
    "other exception",
    "MSR PSTATE",
    "DC ZVA",
    "TLBI",
    "other SYS",
    "WFI",
    "WFE SEV",
    "CLREX",
    "HVC SMC unknown",
    "BR BLR with BTI",
];

/// The kind of the last instruction `trap` of a block (`TERMINAL_KIND_NAMES`).
fn terminal_kind(trap: &Trap) -> usize {
    match *trap {
        Trap::Msr { encoding, .. } => match sysreg::find(encoding) {
            Some(reg::TTBR0_EL1) => 0,
            Some(reg::TTBR1_EL1) => 1,
            _ => 2,
        },
        Trap::Mrs { .. } => 3,
        Trap::Eret | Trap::EretAuth { .. } => 4,
        Trap::Exception(Exception::SupervisorCall(_)) => 5,
        Trap::Exception(_) => 6,
        Trap::MsrPstate { .. } => 7,
        Trap::Sys { encoding, .. } => match (encoding >> 11 & 7, encoding >> 7 & 15) {
            _ if encoding == 3 << 11 | 7 << 7 | 4 << 3 | 1 => 8,
            (0, 8) => 9,
            _ => 10,
        },
        Trap::Wfi => 11,
        Trap::Wfe | Trap::Sev { .. } => 12,
        Trap::ClearExclusive => 13,
        Trap::Hvc(_) | Trap::Smc(_) | Trap::Unknown(_) => 14,
        Trap::BranchRegister { .. } => 15,
    }
}

/// Run the last instruction of the block `tag` that left with `TERMINAL`
/// (card T3-D2) as `Cpu::trap` runs it, where that needs nothing that only
/// the loop holds: not an instruction that a machine claims (an unknown
/// word, a hypercall, a register of its hooks), not `WFI`, not a write of a
/// timer register, and not a register that the CPU notes as missing. An
/// exception and an exception return settle the caches first in the loop:
/// they run here only where nothing was written that the CPU has not seen.
/// Then go on to the next block as `serve_next` finds it.
///
/// 0: nothing ran, and the block leaves with `DONE` for the loop to run
/// the instruction. `jit::TRAPPED`: it ran, and the run leaves. Else the
/// code of the next block.
///
/// # Safety
/// As for `serve_jump`, and `terminal` holds pointers into the CPU that
/// nothing else touches while the code runs.
/// What `Cpu::settle` reads of the memory, each once: the write
/// generation, `Memory::own_generation` and `Memory::code_ends`.
#[derive(Clone, Copy)]
struct Marks {
    generation: u64,
    own_generation: Option<u64>,
    code_ends: Option<u64>,
}

impl Marks {
    #[inline]
    fn of<M: Memory>(memory: &M) -> Self {
        Self {
            code_ends: memory.code_ends(),
            own_generation: memory.own_generation(),
            generation: memory.generation(),
        }
    }

    /// Whether the memory moved since the marks of the last `Cpu::settle`
    /// (`generation`, `own_generation`, `code_ends`) in a way that starts a
    /// new epoch, beside a store of this CPU into its code
    /// (`Side::code_written`). A memory whose CPUs keep their code under
    /// watch words counts the writes that ended translated code
    /// (`Memory::code_ends`): only such a write can change the bytes of a
    /// block whose stamp holds. A write of a device or of another CPU into a
    /// page without code, and a write to a device, move the generation and
    /// leave every block as it was (card #1284). Any other memory: the
    /// generation moved by more than the writes of this CPU.
    #[inline]
    fn moved(&self, generation: u64, own_generation: u64, code_ends: u64, own_writes: u64) -> bool {
        if let Some(ends) = self.code_ends {
            return ends != code_ends;
        }
        // A memory that counts the moves of its own writes knows them better
        // than the CPU: a store into a page without code moves nothing.
        let own = match self.own_generation {
            Some(count) => count.wrapping_sub(own_generation),
            None => own_writes,
        };
        self.generation != generation.wrapping_add(own)
    }
}

unsafe fn serve_terminal<M: Memory>(env: &mut Env<M>, tag: *mut std::ffi::c_void) -> u64 {
    let Some(lookup) = env.lookup else {
        return 0;
    };
    let Some(terminal) = lookup.terminal else {
        return 0;
    };
    // SAFETY: the caller's promise.
    let from = unsafe { &*tag.cast::<Compiled>() };
    env.side.running = Running(from);
    let Some((_, trap)) = from.terminal else {
        return 0;
    };
    // What `Cpu::settle` would find now: a new epoch, which the loop
    // starts. Every kind is held to it, so that a fault of an operation
    // can be taken here too.
    if env.side.code_written
        || Marks::of(&*env.memory).moved(
            terminal.generation,
            terminal.own_generation,
            terminal.code_ends,
            env.side.own_writes,
        )
    {
        env.epoch_left += 1;
        return 0;
    }
    // SAFETY: the state of the CPU, which compiled code does not touch
    // while it calls.
    let state = unsafe { &mut *env.state };
    let levels = || {
        if terminal.lines.is_null() {
            return (terminal.irq, terminal.fiq);
        }
        // SAFETY: the lines of the CPU live while it runs.
        let lines = unsafe { &*terminal.lines };
        (
            lines.irq.load(Ordering::Acquire),
            lines.fiq.load(Ordering::Acquire),
        )
    };
    let (mut irq, mut fiq) = levels();
    let pc = state.pc();
    let next = pc.wrapping_add(4);
    let el0 = state.context.el == 0;
    let sctlr = state.sctlr();
    let el = state.context.el;
    let what = env.side.asked.as_ref().and_then(|_| What::of(&trap, state));
    let done = match trap {
        Trap::Exception(exception) => Err(exception),
        // `BR` and `BLR` with BTI (N16) read the page of the branch, and
        // the next instruction is the loop's to check: the loop runs them.
        Trap::Unknown(_)
        | Trap::Hvc(_)
        | Trap::Smc(_)
        | Trap::Wfi
        | Trap::BranchRegister { .. } => return 0,
        Trap::Eret if el0 => Err(Exception::Undefined),
        // The checked return runs in the loop.
        Trap::EretAuth { .. } => return 0,
        Trap::Eret => {
            exception::exception_return(state);
            env.side.mmu.set_pan(state.pan);
            if state.has_el2() {
                env.side.mmu.sync(state);
            }
            env.side.returned();
            Ok(None)
        }
        Trap::ClearExclusive => {
            env.side.exclusive = None;
            Ok(Some(next))
        }
        Trap::Wfe if el0 && sctlr & sctlr::NTWE == 0 => Err(Exception::WaitTrap(true)),
        Trap::Wfe if hyp_traps_wait(state, true) => Err(Exception::WaitTrapEl2(true)),
        // The event register and the wait are the loop's (card #1607).
        Trap::Wfe | Trap::Sev { .. } => return 0,
        // SPRR and GXF: the core answers before the hook of the machine, as
        // in the loop. A name that is undefined here is the loop's.
        Trap::Mrs { encoding, rt } | Trap::Msr { encoding, rt }
            if crate::gxf::present(state) && crate::gxf::owns(encoding) =>
        {
            let write = matches!(trap, Trap::Msr { .. });
            match guarded_register(state, env.side, encoding, rt, write) {
                Some(Ok(())) => Ok(Some(next)),
                _ => return 0,
            }
        }
        Trap::Mrs { encoding, rt } | Trap::Msr { encoding, rt }
            if sysreg::find(encoding).is_none() =>
        {
            // SAFETY: the hooks of the CPU live while it runs, and nothing
            // changes them there.
            let hooks = unsafe { &*terminal.hooks };
            let write = matches!(trap, Trap::Msr { .. });
            let value = match rt {
                31 => 0,
                n => state.x(usize::from(n)),
            };
            let Some(read) = hooked(hooks, state, encoding, write.then_some(value)) else {
                return 0;
            };
            if write {
                // The write can have raised or lowered a line of this CPU.
                (irq, fiq) = levels();
            } else if rt != 31 {
                state.set_x(usize::from(rt), read);
            }
            Ok(Some(next))
        }
        Trap::Mrs { encoding, rt } | Trap::Msr { encoding, rt } => {
            let write = matches!(trap, Trap::Msr { .. });
            let Some(row) = sysreg::find(encoding) else {
                return 0;
            };
            match sysreg::check(row, write, state) {
                Ok(()) if write && timer_row(sysreg::redirect(row, state)) => return 0,
                Ok(()) => {
                    let row = sysreg::redirect(row, state);
                    let clock = terminal.clock;
                    access_register(state, env.side, (&clock, irq, fiq), row, rt, write);
                    Ok(Some(next))
                }
                Err(Denied::Undefined) => return 0,
                Err(Denied::Trapped) => Err(Exception::SystemTrap(sysreg::trap_iss(
                    encoding,
                    rt.into(),
                    write,
                ))),
                Err(Denied::TrappedEl2) => Err(Exception::SystemTrapEl2(sysreg::trap_iss(
                    encoding,
                    rt.into(),
                    write,
                ))),
                Err(Denied::Fp) => Err(Exception::FpAccess),
            }
        }
        Trap::MsrPstate { field, immediate } => {
            let done = pstate(state, field, immediate).map(|()| Some(next));
            env.side.mmu.set_pan(state.pan);
            done
        }
        Trap::Sys { encoding, rt, read } => {
            match operation(state, env.side, env.memory, encoding, rt, read) {
                Ok(Some(done)) => done.map(|()| Some(next)),
                Ok(None) => return 0,
                Err(stop) => {
                    env.stop = Some(stop);
                    return THUNK_LEFT;
                }
            }
        }
    };
    match done {
        Ok(Some(next)) => state.set_pc(next),
        Ok(None) => {}
        Err(exception) => {
            let cause = Cause::Exception(exception);
            exception::enter(state, cause, pc);
            env.side.mmu.set_pan(state.pan);
            if state.has_el2() {
                env.side.mmu.sync(state);
            }
            // SAFETY: the caller's promise.
            unsafe {
                *terminal.exceptions += 1;
                *terminal.taken = Some(Taken {
                    cause,
                    from: pc,
                    to: state.pc(),
                });
            }
        }
    }
    env.side.count(what, el, false);
    let kind = terminal_kind(&trap);
    // SAFETY: the caller's promise.
    let code = unsafe { serve_next(env, lookup, terminal, irq, fiq) };
    if code == 0 {
        env.trapped[kind] += 1;
        jit::TRAPPED
    } else {
        env.terminals[kind] += 1;
        code
    }
}

/// An `MRS` or an `MSR` of the value `write` of `encoding`, which has no
/// row, by the register hook of the machine, where the thunk may ask it
/// (`Hooks::thunk_reads`, `Hooks::thunk_writes`): what an `MRS` reads.
/// `None`: the loop runs the instruction, as it does for one that a bit of
/// EL2 traps, and where the hook has no answer.
fn hooked(hooks: &Hooks, state: &mut State, encoding: u16, write: Option<u64>) -> Option<u64> {
    let named = match write {
        None => hooks.thunk_reads,
        Some(_) => hooks.thunk_writes,
    };
    if !named.contains(&encoding)
        || (state.context.guest && sysreg::hyp_traps(encoding, write.is_some(), state))
    {
        return None;
    }
    let hook = hooks.register.as_ref()?;
    let retired = std::mem::replace(&mut state.retired, crate::state::UNCOUNTED);
    let read = hook(state, encoding, write);
    state.retired = retired;
    read
}

/// The code of the block at the PC after the thunk ran the last
/// instruction of a block (card T3-D2), when the loop would run that code
/// next without a step of its own, else 0. The loop takes its mail, looks
/// at the code again after a store into it, reads the interrupt lines and
/// takes an interrupt or the illegal state, and leaves for its owner;
/// before a run it empties the jump cache, drops a part of it (`drop_jumps`)
/// or moves its address space for
/// a change of the translation (`execute`). Here the same, and the level
/// of the new context goes into the context of the run: the tables of the
/// fast TLB, and the level of the accesses of the thunk. The block is found
/// as `serve_jump` finds it, in the context of the state now.
///
/// # Safety
/// As for `serve_terminal`.
unsafe fn serve_next<M: Memory>(
    env: &mut Env<M>,
    lookup: JumpLookup,
    terminal: Terminal,
    irq: bool,
    fiq: bool,
) -> u64 {
    env.side.take_mail();
    // SAFETY: the caller's promise.
    unsafe { env.came_back() };
    if env.side.code_written {
        return 0;
    }
    // SAFETY: the caller's promise.
    let state = unsafe { &*env.state };
    // A PSTATE.BTYPE that the next instruction is checked against (N16),
    // from an exception return: the loop checks it.
    if state.il
        || state.btype != 0
        || state.btype_held != 0
        || exception::pending(state, irq, fiq).is_some()
    {
        return 0;
    }
    if !terminal.lines.is_null() {
        // SAFETY: as in `serve_terminal`.
        let lines = unsafe { &*terminal.lines };
        if lines.leave.load(Ordering::Relaxed) {
            return 0;
        }
    }
    // SAFETY: the caller's promise. Only the cells of the jump cache are
    // touched.
    let jit = unsafe { &*lookup.jit };
    let changes = env.side.mmu.changes();
    if changes != lookup.changes {
        let jumps = env.side.mmu.jump_changes();
        // SAFETY: the caller's promise.
        let seen = unsafe { &mut *terminal.seen };
        if *seen != jumps {
            jit.hide_jumps_shared();
            env.clears += 1;
            *seen = jumps;
            env.side.mmu.forget_jumps();
        } else {
            drop_jumps(jit, &mut env.side.mmu);
        }
        // The jump cache holds the translation of now: a miss can be
        // served again.
        if let Some(lookup) = &mut env.lookup {
            lookup.changes = changes;
        }
    }
    let context = state.context;
    let user = context.el == 0;
    env.side.user = user;
    let moved = jit.set_jump_space_shared(env.side.mmu.jump_space(user));
    env.spaces += u64::from(moved);
    if moved || changes != lookup.changes {
        // SAFETY: the context of the run, which compiled code does not
        // hold while it calls.
        unsafe { jit.tag_context(env.context) };
    }
    // The tables as `run_chained` sets them for a run that starts here:
    // those of the level now. One of the level that the run started at
    // would let EL0 store through EL1's entries after an `ERET`, and EL1
    // skip PAN through EL0's after an `SVC`.
    if jit.memory() != jit::Memory::Thunk
        && let Some(fast) = env.side.mmu.fast()
    {
        let level = usize::from(!user);
        // SAFETY: as above.
        unsafe {
            (*env.context).reads = fast.table(level, false);
            (*env.context).user_reads = fast.table(0, false);
            (*env.context).writes = fast.table(level, true);
            (*env.context).user_writes = fast.table(0, true);
        }
    }
    let pc = state.pc();
    if pc & 3 != 0 || !mmu::canonical(pc) {
        return 0;
    }
    let Some((phys, span)) = fetch(env, pc, user) else {
        return 0;
    };
    // `Mmu::note_code`: the loop takes the tag of now.
    if env.side.mmu.changes() != changes {
        return 0;
    }
    // SAFETY: the caller's promise.
    unsafe { serve_from(env, lookup, (phys, context), pc, context_key(context), span) }
}

/// The code of the block `block` in the blocks of the CPU, when the loop
/// would run it next as it is, filled into the jump cache for `pc` in the
/// context of `key`. Else 0.
///
/// # Safety
/// As for `serve_jump`.
#[inline(always)]
unsafe fn serve_from<M: Memory>(
    env: &mut Env<M>,
    lookup: JumpLookup,
    block: BlockKey,
    pc: u64,
    key: u64,
    span: u8,
) -> u64 {
    if !lookup.shared.is_null() {
        // SAFETY: the caller's promise.
        return unsafe { shared::serve_shared(env, lookup, block, pc, key, span) };
    }
    // SAFETY: the caller's promise. Only the entry is read.
    let (cache, jit) = unsafe { (&*lookup.blocks, &*lookup.jit) };
    let seen = Seen {
        cache,
        epoch: lookup.epoch,
        check: lookup.check,
    };
    run::serve(&seen, jit, &block, pc, key, span)
}

/// Drop from the jump cache of `jit` what the invalidations since the last
/// call named (card #2990). A run of compiled code may hold the JIT, from
/// its thunk.
#[inline]
fn drop_jumps(jit: &jit::Jit, mmu: &mut Mmu) {
    if mmu.jump_drops().is_empty() {
        return;
    }
    for drop in mmu.jump_drops() {
        match *drop {
            JumpDrop::Pages { page, count } => jit.drop_jump_pages(page, count),
            JumpDrop::Asid(asid) => {
                for space in mmu.jump_spaces_of(asid) {
                    jit.drop_jump_space(space);
                }
            }
        }
    }
    mmu.forget_jump_drops();
}

/// log2 of the size of the mapping that the instruction at `pc` was just
/// fetched through, for its entry of the jump cache. The entry of the TLB
/// says it; without one, and for a PC with a tag, whose place in the TLB can
/// hold the translation of a data address, it is not known. `None`: no entry
/// may be made (`Mmu::fetch_span`).
#[inline]
fn fetch_span(mmu: &mut Mmu, pc: u64, user: bool) -> Option<u8> {
    if !mmu::canonical(pc) {
        return user.then_some(jit::SPAN_UNKNOWN);
    }
    mmu.fetch_span(pc, user)
}

/// The physical address of the instruction at `pc`, canonical and a multiple of
/// 4, and log2 of the size of its mapping: from the TLB, or from a walk that
/// fills it, as the thunk of a load makes one (macos-m1 card #3783). `None`: it
/// cannot be fetched. Nothing changed then, and the loop takes the fault.
#[inline(always)]
fn fetch<M: Memory>(env: &mut Env<M>, pc: u64, user: bool) -> Option<(u64, u8)> {
    let hit = env.side.mmu.hit_fetch(pc, user);
    if hit.is_some() || env.replay.is_some() {
        return hit;
    }
    fetch_walk(env, pc, user)
}

#[cold]
#[inline(never)]
fn fetch_walk<M: Memory>(env: &mut Env<M>, pc: u64, user: bool) -> Option<(u64, u8)> {
    let mmu = &mut env.side.mmu;
    mmu.translate(env.memory, pc, Kind::Execute, user).ok()?;
    mmu.hit_fetch(pc, user)
}

/// Serve a miss of the jump cache from the thunk (`jit::JUMP`, card J10):
/// the code of the block at the PC of the state, when the loop would run
/// that block's code next without a step of its own. That is: the PC has a
/// translation for an instruction fetch (`fetch`), the block is in its
/// entry of the cache for the same context as the block that left, it was
/// seen in this epoch, its code is current, and K3 has no check of it left.
/// Nothing moved since the run started: no store into translated code, no
/// change of the MMU. The entry of the jump cache is filled as `make_link`
/// fills it. 0: the block leaves with `LOOKUP`, and the loop does it all.
///
/// The loop also reads the interrupt lines, the mail and the timer before a
/// block; a hit of the jump cache does not, and neither does this: a kick
/// ends the run at the next block head for those (H10c).
///
/// # Safety
/// As for `thunk`, and `left` is the key of the context that the block left
/// in (`jit::Chain::key`). The blocks of the lookup and the JIT live while the code runs, and nothing holds a
/// reference into them.
unsafe fn serve_jump<M: Memory>(env: &mut Env<M>, left: u64) -> u64 {
    let Some(lookup) = env.lookup else {
        return 0;
    };
    if env.side.code_written || env.side.mmu.changes() != lookup.changes {
        return 0;
    }
    // SAFETY: the caller's promise.
    let state = unsafe { &*env.state };
    let pc = state.pc();
    let context = state.context;
    let key = context_key(context);
    if key != left || pc & 3 != 0 || !mmu::canonical(pc) {
        return 0;
    }
    let Some((phys, span)) = fetch(env, pc, context.el == 0) else {
        return 0;
    };
    // `Mmu::note_code`: the loop takes the tag of now.
    if env.side.mmu.changes() != lookup.changes {
        return 0;
    }
    // SAFETY: the caller's promise.
    let code = unsafe { serve_from(env, lookup, (phys, context), pc, key, span) };
    env.served += u64::from(code != 0);
    code
}

/// What the thunk returns when the block leaves.
const THUNK_LEFT: u64 = 2;

/// The thunk of compiled code (3e DESIGN.md J1): it runs the operation
/// `index` of `block` as the interpreter does. The emitter put every word
/// that the operation reads into the frame, and reads what it writes from
/// there.
///
/// # Safety
/// `env` is the `Env<M>` of the run, `block` the `Compiled` whose code
/// runs (its tag), and `index` one of its operations, which `compile`
/// checked against the frame.
unsafe extern "sysv64" fn thunk<M: Memory>(
    env: *mut std::ffi::c_void,
    index: u64,
    tag: *mut std::ffi::c_void,
) -> u64 {
    // SAFETY: the caller's promise. Compiled code holds no reference into
    // the environment or the block while it calls.
    let env = unsafe { &mut *env.cast::<Env<M>>() };
    if index & !u64::from(u32::MAX) == jit::JUMP {
        // SAFETY: as above.
        return unsafe { serve_jump(env, index & u64::from(u32::MAX)) };
    }
    if index == jit::TERMINAL {
        // SAFETY: as above.
        return unsafe { serve_terminal(env, tag) };
    }
    // SAFETY: as above: the block is alive while its code runs.
    let compiled = unsafe { &*tag.cast::<Compiled>() };
    env.side.running = Running(compiled);
    let request = index & !u64::from(u32::MAX);
    let Some(op) = compiled.ops().get((index & u64::from(u32::MAX)) as usize) else {
        env.stop = Some(host(
            "compiled code asked for an operation that its record does not have",
        ));
        return THUNK_LEFT;
    };
    // SAFETY: as above, and the code holds no reference into its frame.
    let frame = unsafe { compiled.frame_words(env.frame) };
    let bytes = || match op.code {
        Code::Load1 | Code::Store1 => 1u8,
        Code::Load2 | Code::Store2 => 2,
        Code::Load4 | Code::Store4 => 4,
        Code::LoadPair | Code::StorePair => 16,
        Code::Zero => jit::ZERO_BYTES,
        _ => 8,
    };
    match request {
        0 => {}
        jit::MISS => env.misses += 1,
        jit::WATCHED => {
            // An inlined store into a page whose watch word it found odd
            // after its write: the stamps move, as `store` moves them.
            let mut bytes = bytes();
            let mut at = frame[usize::from(op.a)];
            if op.code == Code::Zero {
                at &= !(ZERO_BLOCK as u64 - 1);
            }
            // An unprivileged store hit in the EL0 table (card #1221).
            let mut unprivileged = op.aux & UNPRIVILEGED != 0;
            if op.code == Code::Access {
                let access = &compiled.accesses()[op.imm as usize];
                let Some((address, size, _, Some(_))) = access.atomic_done(frame) else {
                    // A compare that found another value wrote nothing.
                    return 0;
                };
                (at, bytes) = (address, size);
                unprivileged = access.inline_atomic().is_some_and(|atomic| atomic.user);
            }
            let level = usize::from(!env.side.user && !unprivileged);
            // A pair hits as an access of 8 bytes in one page.
            if let Some(phys) = env
                .side
                .mmu
                .fast()
                .and_then(|fast| fast.lookup(level, true, at, bytes.min(8)))
                .map(|entry| entry.phys)
            {
                env.side
                    .wrote_watched(env.memory, phys | (at & 0xfff), usize::from(bytes));
                let changes = env.side.mmu.changes();
                env.side.tell_code(env.memory);
                // SAFETY: as above.
                unsafe { env.came_back() };
                // Code mail, or an invalidation of the TLB, that the CPU
                // took while it waited: the links and the jump cache of the
                // run follow translations that are gone.
                if env.side.code_written || env.side.mmu.changes() != changes {
                    // SAFETY: the context of the run, which compiled code
                    // does not hold while it calls.
                    unsafe { jit::seat::kick(env.context) };
                }
            }
            return 0;
        }
        jit::WAITED => {
            // An inlined atomic, while a CPU waits in `WFE` with a mark.
            env.side.nudge();
            return 0;
        }
        jit::LOGGED => {
            // A hit of a block compiled for a CPU that keeps its accesses.
            if op.code == Code::Access {
                let access = &compiled.accesses()[op.imm as usize];
                if let (Some(log), Some((address, bytes, old, new))) =
                    (&mut env.side.log, access.atomic_done(frame))
                {
                    let mut push = |value, write| {
                        log.push(Access {
                            address,
                            bytes,
                            value,
                            write,
                        });
                    };
                    push(old, false);
                    if let Some(new) = new {
                        push(new, true);
                    }
                }
                return 0;
            }
            if op.code == Code::Zero {
                env.side.log_zero(frame[usize::from(op.a)]);
                return 0;
            }
            let bytes = bytes();
            let write = matches!(
                op.code,
                Code::Store1 | Code::Store2 | Code::Store4 | Code::Store8 | Code::StorePair
            );
            // A pair is one access of 16 bytes in the log, as `load_pair`
            // and `store_pair` make it there.
            let value = match op.code {
                Code::StorePair => {
                    u128::from(frame[usize::from(op.b)])
                        | u128::from(frame[usize::from(op.dst)]) << 64
                }
                Code::LoadPair => {
                    u128::from(frame[usize::from(op.dst)])
                        | u128::from(frame[usize::from(op.dst) + 1]) << 64
                }
                _ => u128::from(frame[usize::from(if write { op.b } else { op.dst })]),
            };
            if let Some(log) = &mut env.side.log {
                log.push(Access {
                    address: frame[usize::from(op.a)],
                    bytes,
                    value: value & bits_mask(bytes),
                    write,
                });
            }
            return 0;
        }
        _ => {
            env.stop = Some(host("compiled code asked the thunk for nothing it knows"));
            return THUNK_LEFT;
        }
    }
    if (op.code as u8) < FIRST_EFFECT {
        // SAFETY: `compile` checked every operation against the frame and
        // the generic operations of the block.
        if unsafe { block::step_unchecked(op, frame, compiled.generics()) } {
            return 0;
        }
        env.stop = Some(host("an arithmetic operation outside its domain"));
        return THUNK_LEFT;
    }
    // SAFETY: the state of the CPU, which compiled code does not touch
    // while it calls.
    let state = unsafe { &mut *env.state };
    let written = env.side.code_written;
    let changes = env.side.mmu.changes();
    let done = if op.code == Code::Guard {
        if (frame[usize::from(op.a)] != 0) != (op.aux != 0) {
            let guarded = record::unpacked_guard(op.imm);
            Body::guard(op.imm as u32, guarded, frame, env.memory, env.side)
        } else {
            Ok(())
        }
    } else {
        Body::effect(
            op,
            frame,
            compiled.accesses(),
            compiled.calls(),
            &[],
            state,
            env.memory,
            env.side,
            compiled.instructions == 1,
        )
    };
    // SAFETY: as above.
    unsafe { env.came_back() };
    match done {
        Ok(()) => {
            // A block of one instruction made a store into a page of
            // translated code: no block after it may run before the loop
            // looked at the code again (H11).
            // So did code mail that the CPU took while it waited (a store
            // tells the other CPUs and waits for them, J7c). An
            // invalidation of the TLB that it took then leaves the links
            // and the jump cache of the run on translations that are gone:
            // the run ends, and the next one drops them from the jump cache.
            if (!written && env.side.code_written) || env.side.mmu.changes() != changes {
                // SAFETY: the context of the run, which compiled code does
                // not hold while it calls.
                unsafe { jit::seat::kick(env.context) };
            }
            0
        }
        Err(failed) => {
            env.failed = Some(failed);
            THUNK_LEFT
        }
    }
}

/// A pure helper call of compiled code, called by the code itself in place
/// of the thunk (3e DESIGN.md H12): `index` is the call in the block.
///
/// # Safety
/// As for `thunk`: `env` is the `Env` of the run, `tag` the `Compiled` whose
/// code runs, and `index` one of its calls.
unsafe extern "sysv64" fn pure_call(
    env: *mut std::ffi::c_void,
    index: u64,
    tag: *mut std::ffi::c_void,
) -> u64 {
    // SAFETY: the caller's promise: the block is alive while its code runs.
    let compiled = unsafe { &*tag.cast::<Compiled>() };
    let call = &compiled.calls()[index as usize];
    // SAFETY: as above, and the code holds no reference into its frame. The
    // head of an `Env` is an `EnvHead`.
    let frame = unsafe { compiled.frame_words((*env.cast::<EnvHead>()).frame) };
    let HelperFn::Pure(function) = call.function else {
        // SAFETY: the caller's promise, which is that of `ordered_call`.
        return unsafe { ordered_call(env, index, tag) };
    };
    let mut args = [0u128; CALL_ARGUMENTS];
    for (arg, place) in args.iter_mut().zip(&call.args) {
        *arg = place.read(frame);
    }
    let (place, mask) = call.results[0];
    place.write(frame, function(&args[..call.args.len()]) & mask);
    0
}

/// An ordered helper call of compiled code, as `pure_call`. The helper
/// sees the state as the thunk shows it (`Body::call`).
///
/// # Safety
/// As for `pure_call`.
unsafe extern "sysv64" fn ordered_call(
    env: *mut std::ffi::c_void,
    index: u64,
    tag: *mut std::ffi::c_void,
) -> u64 {
    // SAFETY: as for `pure_call`, and compiled code does not touch the
    // state while it calls.
    let (compiled, frame, state) = unsafe {
        let env = &*env.cast::<EnvHead>();
        let compiled = &*tag.cast::<Compiled>();
        (compiled, compiled.frame_words(env.frame), &mut *env.state)
    };
    Body::call(&compiled.calls()[index as usize], frame, state);
    0
}

/// The thunk of a replay of K3: the loads and stores of the block are
/// served from the replay, and every other operation runs as `thunk` runs
/// it. A thunk of its own, so that the thunk of a plain run stays as it is.
///
/// # Safety
/// As for `thunk`, and the `Env<M>` holds a replay.
unsafe extern "sysv64" fn replay_thunk<M: Memory>(
    env: *mut std::ffi::c_void,
    index: u64,
    tag: *mut std::ffi::c_void,
) -> u64 {
    // A replay checks one block, and serves no miss of the jump cache and
    // no last instruction (the loop runs it).
    if index & !u64::from(u32::MAX) == jit::JUMP || index == jit::TERMINAL {
        return 0;
    }
    // SAFETY: the caller's promise. The references end before `thunk`
    // makes its own.
    let done = unsafe {
        let env = &mut *env.cast::<Env<M>>();
        let compiled = &*tag.cast::<Compiled>();
        // A replay runs on the empty tables of the fast TLB: every access
        // misses, and comes here with `MISS` beside its index.
        let op = compiled.ops().get((index & u64::from(u32::MAX)) as usize);
        let frame = compiled.frame_words(env.frame);
        match (env.replay.as_deref_mut(), op) {
            (Some(replay), Some(op)) => replay.access(op, frame, compiled.accesses()),
            _ => None,
        }
    };
    let Some(done) = done else {
        // SAFETY: the caller's promise.
        return unsafe { thunk::<M>(env, index, tag) };
    };
    // SAFETY: as above.
    let env = unsafe { &mut *env.cast::<Env<M>>() };
    match done {
        Ok(()) => 0,
        Err(Some(failed)) => {
            env.failed = Some(failed);
            THUNK_LEFT
        }
        Err(None) => {
            env.stop = Some(host("K3: the compiled block differs in its accesses"));
            THUNK_LEFT
        }
    }
}

/// The replay of K3 (3e DESIGN.md): the accesses that the interpreter made
/// in a block, which the compiled block of the same entry state must make
/// again in the same order. A load gets the value of the log, and a store
/// is compared with the log and not made. When the log is spent at an
/// access, the interpreter's block left there: the access fails as it did.
struct Replay {
    log: Vec<Access>,
    next: usize,
    /// What each exclusive store did: wrote, reports success.
    outcomes: Vec<(bool, bool)>,
    next_outcome: usize,
    /// How an access of the interpreter's block failed, when one did.
    ended: Option<(u32, Failed)>,
    /// The exit that the compiled block left through at the end of the log.
    left: Option<u32>,
    /// The first difference.
    difference: Option<String>,
}

impl Replay {
    fn differ(&mut self, what: String) {
        if self.difference.is_none() {
            self.difference = Some(what);
        }
    }

    /// The log is spent at an access that leaves through `exit`.
    fn end(&mut self, exit: u32, what: &str) -> Result<u128, Option<(u32, Failed)>> {
        match self.ended.take() {
            Some((_, failed)) => {
                self.left = Some(exit);
                Err(Some((exit, failed)))
            }
            None => {
                self.differ(format!(
                    "{what}, which the interpreter did not make: its log ends after {} accesses",
                    self.log.len()
                ));
                Err(None)
            }
        }
    }

    fn load(&mut self, exit: u32, address: u64, bytes: u8) -> Result<u128, Option<(u32, Failed)>> {
        match self.log.get(self.next).copied() {
            Some(access) if !access.write && access.address == address && access.bytes == bytes => {
                self.next += 1;
                Ok(access.value)
            }
            Some(access) => {
                self.differ(format!(
                    "access {}: a load of {bytes} bytes at {address:#x}, the interpreter {access:x?}",
                    self.next
                ));
                Err(None)
            }
            None => self.end(exit, &format!("a load of {bytes} bytes at {address:#x}")),
        }
    }

    fn store(
        &mut self,
        exit: u32,
        address: u64,
        bytes: u8,
        value: u128,
    ) -> Result<(), Option<(u32, Failed)>> {
        let value = value & bits_mask(bytes);
        let made = Access {
            address,
            bytes,
            value,
            write: true,
        };
        match self.log.get(self.next).copied() {
            Some(access) if access == made => {
                self.next += 1;
                Ok(())
            }
            Some(access) => {
                self.differ(format!(
                    "access {}: {made:x?}, the interpreter {access:x?}",
                    self.next
                ));
                Err(None)
            }
            None => self.end(exit, &format!("{made:x?}")).map(|_| ()),
        }
    }

    /// The access of `op` from the log: `None` for an operation that is no
    /// access. The error: the exit and why, or none for a difference.
    fn access(
        &mut self,
        op: &Op,
        frame: &mut [u64],
        accesses: &[Access16],
    ) -> Option<Result<(), Option<(u32, Failed)>>> {
        let exit = op.imm as u32;
        let bytes = |code: Code| match code {
            Code::Load1 | Code::Store1 => 1,
            Code::Load2 | Code::Store2 => 2,
            Code::Load4 | Code::Store4 => 4,
            _ => 8,
        };
        Some(match op.code {
            Code::Load1 | Code::Load2 | Code::Load4 | Code::Load8 => self
                .load(exit, frame[usize::from(op.a)], bytes(op.code))
                .map(|value| frame[usize::from(op.dst)] = value as u64),
            Code::Store1 | Code::Store2 | Code::Store4 | Code::Store8 => self.store(
                exit,
                frame[usize::from(op.a)],
                bytes(op.code),
                frame[usize::from(op.b)].into(),
            ),
            // A pair is one access of 16 bytes in the log, as
            // `load_pair` and `store_pair` make it there.
            Code::LoadPair => self.load(exit, frame[usize::from(op.a)], 16).map(|value| {
                frame[usize::from(op.dst)] = value as u64;
                frame[usize::from(op.dst) + 1] = (value >> 64) as u64;
            }),
            Code::StorePair => self.store(
                exit,
                frame[usize::from(op.a)],
                16,
                u128::from(frame[usize::from(op.b)]) | u128::from(frame[usize::from(op.dst)]) << 64,
            ),
            Code::Zero => zero_accesses(frame[usize::from(op.a)])
                .try_for_each(|part| self.store(exit, part.address, part.bytes, part.value)),
            Code::Access => match accesses[op.imm as usize] {
                Access16::Read {
                    address,
                    result,
                    bytes,
                    exit,
                    ..
                } => self
                    .load(exit, frame[usize::from(address)], bytes)
                    .map(|value| result.write(frame, value)),
                Access16::Write {
                    address,
                    value,
                    bytes,
                    exclusive,
                    exit,
                    ..
                } => {
                    let (at, value) = (frame[usize::from(address)], value.read(frame));
                    match exclusive {
                        None => self.store(exit, at, bytes, value),
                        Some(result) => match self.outcomes.get(self.next_outcome).copied() {
                            Some((wrote, succeeded)) => {
                                self.next_outcome += 1;
                                let stored = if wrote {
                                    self.store(exit, at, bytes, value)
                                } else {
                                    Ok(())
                                };
                                stored.map(|()| frame[usize::from(result)] = u64::from(!succeeded))
                            }
                            None => self
                                .end(
                                    exit,
                                    &format!("an exclusive store of {bytes} bytes at {at:#x}"),
                                )
                                .map(|_| ()),
                        },
                    }
                }
                // The read of the log gives the old value, and the write
                // that the operation makes of it, if any, is compared with
                // the next entry (`Side::atomic` logs both).
                Access16::Atomic {
                    address,
                    operands,
                    result,
                    bytes,
                    op,
                    exit,
                    ..
                } => {
                    let at = frame[usize::from(address)];
                    let mask = bits_mask(bytes);
                    let rmw = crate::lift::atomic::rmw(op, operands[1].read(frame) & mask);
                    let operand = operands[0].read(frame) & mask;
                    self.load(exit, at, bytes).and_then(|old| {
                        if let Some(new) = rmw.apply(old, operand, usize::from(bytes)) {
                            self.store(exit, at, bytes, new)?;
                        }
                        result.write(frame, old);
                        Ok(())
                    })
                }
            },
            _ => return None,
        })
    }
}

/// Whether two runs of a block ended the same way.
fn same_end(a: &(u32, Option<Halt>), b: &(u32, Option<Halt>)) -> bool {
    a.0 == b.0
        && match (&a.1, &b.1) {
            (None, None) | (Some(Halt::Taken), Some(Halt::Taken)) => true,
            // Compiled code leaves through a side exit as through its end.
            (None | Some(Halt::Branch), None | Some(Halt::Branch)) => true,
            (Some(Halt::Retry), Some(Halt::Retry)) => true,
            (Some(Halt::Stop(a)), Some(Halt::Stop(b))) => a == b,
            (Some(Halt::Raise(a)), Some(Halt::Raise(b))) => a == b,
            _ => false,
        }
}

/// How a run of a block ended, as a line of a K3 report.
fn halt_text(done: &(u32, Option<Halt>)) -> String {
    let halt = match &done.1 {
        None => "the end of the block".to_string(),
        Some(Halt::Stop(stop)) => format!("{stop:?}"),
        Some(Halt::Taken) => "an exception taken".to_string(),
        Some(Halt::Raise(exception)) => format!("{exception:x?}"),
        Some(Halt::Retry) => "a store into translated code".to_string(),
        Some(Halt::Branch) => "a side exit".to_string(),
    };
    format!("{} instructions, then {halt}", done.0)
}

/// The access of the state that compiled code makes in place of a call of
/// the ordered helper `helper`, whose first argument is the constant
/// `argument` (card #3123): a load of the word that `READ_WORD` reads, and
/// the bits that `MASK_INTERRUPTS` sets, the byte of `SELECT_SP`, and a store of `value`, its second
/// argument, that `WRITE_WORD` makes.
fn state_access(
    helper: &'static Helper,
    argument: Option<u128>,
    value: Option<Place>,
) -> Option<jit::StateAccess> {
    if std::ptr::eq(helper, &stored::MASK_INTERRUPTS) {
        return Some(jit::StateAccess::SetBits {
            offset: stored::DAIF,
            bits: argument? as u8 & 15,
        });
    }
    if std::ptr::eq(helper, &stored::SELECT_SP) {
        return Some(jit::StateAccess::SetByte {
            offset: stored::SP_SEL,
            value: argument?.try_into().ok()?,
        });
    }
    let writes = std::ptr::eq(helper, &stored::WRITE_WORD);
    if !writes && !std::ptr::eq(helper, &stored::READ_WORD) {
        return None;
    }
    let place = stored::Word::of_id(u64::try_from(argument?).ok()?)?.place();
    if writes {
        let value = value.filter(|value| !value.wide && place.bytes == 8)?;
        return Some(jit::StateAccess::Store {
            offset: place.offset,
            value: value.slot,
        });
    }
    Some(jit::StateAccess::Load {
        offset: place.offset,
        bytes: place.bytes,
        shift: place.shift,
    })
}

/// The words of a place.
fn place_words(place: Place) -> impl Iterator<Item = Slot> {
    std::iter::once(place.slot).chain(place.wide.then_some(place.slot + 1))
}

/// The function that compiled code calls for the pure call of `helper` with
/// `args` (`helpers::in_registers_of`).
fn in_registers(
    graph: &Graph,
    helper: &Helper,
    args: &[ScalarId],
) -> Option<crate::helpers::InRegisters> {
    let code = args
        .first()
        .and_then(|id| match graph.scalars[*id].operation {
            Operation::Constant(value) => Some(value),
            _ => None,
        });
    crate::helpers::in_registers_of(helper, code)
}

/// The call of `call` with its words in registers (3e DESIGN.md J13): for
/// a helper with such a function, whose arguments and result are as wide as
/// it says, and whose result needs no mask.
fn register_call(call: &Call) -> Option<jit::Registers> {
    let registers = call.registers?;
    let [(result, mask)] = call.results[..] else {
        return None;
    };
    let whole = if registers.wide_result {
        u128::MAX
    } else {
        u64::MAX.into()
    };
    if result.wide != registers.wide_result || mask != whole {
        return None;
    }
    let mut args = Vec::with_capacity(7);
    for (at, index) in registers.args.iter().enumerate() {
        let place = *call.args.get(usize::from(*index))?;
        if place.wide != (at < registers.wide) {
            return None;
        }
        args.extend(place_words(place));
    }
    // The emitter has six argument registers and one place on the stack, and
    // the record keeps no call that it takes in them (`Numbers::of`).
    if args.len() != registers.function.words(args.len()) {
        return None;
    }
    Some(jit::Registers {
        function: registers.function.address(),
        args,
        results: place_words(result).collect(),
    })
}

/// What K3 writes into the words of the frame before a replay: a word that
/// the compiled code reads before it writes it shows.
const POISON: u64 = 0x6b33_dead_6b33_dead;

impl Compiled {
    /// Compile the block, or mark it as one that the emitter refuses. `pc`
    /// is the address that it is entered at now, for the perf map. `lifted`
    /// is the whole block and `numbers` what the record keeps of it, as they
    /// were when the record was made. With `sites` and `jumps`, its
    /// exits look for the code of the next block (3e DESIGN.md H5, H6), and
    /// with `serve` a miss of the jump cache asks the thunk first (J10).
    #[allow(clippy::too_many_arguments)]
    fn compile_code(
        &mut self,
        lifted: &Body,
        numbers: &Numbers,
        jit: &mut jit::Jit,
        buffers: &mut ShapeBuffers,
        pc: u64,
        sites: bool,
        jumps: bool,
        verify: bool,
        serve: bool,
        terminal: bool,
    ) {
        // What a leave reads from the frame: its outputs, its address, and
        // every word that its own operations read (card S4). A word that
        // those operations compute first is in the list too, which costs a
        // store of a stale value that they then overwrite. The lists go
        // into the buffers of the CPU (3e DESIGN.md J11).
        let generics = &lifted.generics;
        let calls_of = &lifted.calls;
        let leaves = refill(&mut buffers.leaves, lifted.leaves.len());
        for (leave, words) in lifted.leaves.iter().zip(leaves.iter_mut()) {
            for (_, place) in part(&lifted.leave_outputs, &leave.outputs) {
                words.extend(place_words(*place));
            }
            words.extend(leave.address);
            for op in part(&lifted.leave_ops, &leave.ops) {
                match op.code {
                    Code::Generic => {
                        for place in generics[op.imm as usize].args() {
                            words.extend(place_words(place));
                        }
                    }
                    Code::Call => {
                        for place in &calls_of[op.imm as usize].args {
                            words.extend(place_words(*place));
                        }
                    }
                    Code::Select => words.extend([op.a, op.b, op.imm as Slot]),
                    _ => words.extend([op.a, op.b]),
                }
            }
        }
        let accesses = refill_effects(&mut buffers.accesses, lifted.accesses.len());
        for (access, effect) in lifted.accesses.iter().zip(accesses.iter_mut()) {
            match *access {
                Access16::Read {
                    address,
                    result,
                    exit,
                    ..
                } => {
                    effect.reads.push(address);
                    effect.writes.extend(place_words(result));
                    effect.leave = Some(exit);
                }
                Access16::Write {
                    address,
                    value,
                    exclusive,
                    exit,
                    ..
                } => {
                    effect.reads.push(address);
                    effect.reads.extend(place_words(value));
                    effect.writes.extend(exclusive);
                    effect.leave = Some(exit);
                }
                Access16::Atomic {
                    address,
                    operands,
                    result,
                    exit,
                    ..
                } => {
                    effect.reads.push(address);
                    effect.reads.extend(place_words(operands[0]));
                    effect.reads.extend(place_words(operands[1]));
                    effect.writes.extend(place_words(result));
                    effect.leave = Some(exit);
                    effect.atomic = access.inline_atomic();
                }
            }
        }
        let calls = refill_effects(&mut buffers.calls, lifted.calls.len());
        for (index, (call, effect)) in lifted.calls.iter().zip(calls.iter_mut()).enumerate() {
            for place in &call.args {
                effect.reads.extend(place_words(*place));
            }
            for (place, _) in &call.results {
                effect.writes.extend(place_words(*place));
            }
            // H12: compiled code calls the helper of its kind itself.
            effect.direct = Some((
                match call.function {
                    HelperFn::Pure(_) => pure_call as jit::Thunk as usize as u64,
                    HelperFn::Ordered(_) => ordered_call as jit::Thunk as usize as u64,
                },
                numbers.calls[index].into(),
            ));
            effect.condition = lifted.lazy_condition(call);
            effect.registers = register_call(call);
            effect.state = call.state;
        }
        let (leaves, accesses, calls) = (&*leaves, &*accesses, &*calls);
        // The compiled code sets the PC (3e DESIGN.md H5): the last
        // instruction that the loop runs, else the next PC of the block.
        let next = match (self.terminal, lifted.next) {
            (Some((distance, _)), _) => Some(jit::NextPc::Fixed(distance)),
            (None, Some((place, true))) => Some(jit::NextPc::Relative(place)),
            (None, Some((place, false))) => Some(jit::NextPc::Absolute(place)),
            (None, None) => None,
        };
        let tag: *mut Compiled = self;
        let chain = jit::Chain {
            // Every block works in the frame of the run.
            frame: 0,
            tag: tag as u64,
            key: context_key(self.onward),
            side_key: context_key(self.context),
            page_offset: (self.phys & 0xfff) as u32,
            sites,
            jumps,
            verify,
            serve,
            terminal: terminal && self.terminal.is_some(),
        };
        let shape = jit::Shape {
            ops: &lifted.ops,
            generics: &lifted.generics,
            frame: &lifted.frame,
            accesses,
            calls,
            leaves,
            inputs: &lifted.inputs,
            outputs: &lifted.outputs,
            instructions: self.instructions,
            chain: Some(chain),
            next: next.map(|kind| jit::Next {
                pc: crate::state::slot::PC as u32,
                kind,
            }),
            memory: jit.memory(),
            sides: &lifted.sides,
            narrow: crate::state::slot::NARROW,
            shared: Some(&numbers.ops),
        };
        match jit.compile(&shape) {
            Ok(entry) => {
                self.code = Some(entry);
                self.part = jit
                    .part_of(&entry)
                    .map_or(shared::NO_PART, |part| part as u32);
                self.checks = 0;
                if jit.perf_map() {
                    let label = format!(
                        "a64 {pc:#x} pa {:#x} el{} {} insns",
                        self.phys, self.context.el, self.instructions
                    );
                    // A map that cannot be written is turned off: the
                    // blocks run the same without it.
                    let _ = jit.name(&entry, &label);
                }
            }
            Err(_) => {
                self.code = None;
                self.refused = true;
            }
        }
    }
}

/// The lists of a block that the emitter reads (`jit::Shape`), kept by the
/// CPU from one compile to the next (3e DESIGN.md J11): once they have grown
/// to the size of the blocks, a compile makes no heap call for them.
#[derive(Default)]
struct ShapeBuffers {
    leaves: Vec<Vec<Slot>>,
    accesses: Vec<jit::Effect>,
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
        effect.reads.clear();
        effect.writes.clear();
        effect.leave = None;
        effect.direct = None;
        effect.condition = None;
        effect.registers = None;
        effect.state = None;
        effect.atomic = None;
    }
    effects
}

/// The key of a context in the jump cache (3e DESIGN.md H6): every field,
/// and a bit that no empty entry has. It has at most 32 bits (`jit::Chain::key`).
fn context_key(context: Context) -> u64 {
    1 << 15
        | u64::from(context.el)
        | u64::from(context.sp_sel) << 8
        | u64::from(context.fp) << 9
        | u64::from(context.tbi) << 16
        | u64::from(context.strict) << 24
        | u64::from(context.uao) << 25
        | u64::from(context.naa) << 26
        | u64::from(context.lse2) << 27
        | u64::from(context.guest) << 28
        | u64::from(context.sprr) << 29
        | u64::from(context.gxf) << 30
        | u64::from(context.zva) << 31
        | u64::from(context.apctl) << 10
}

/// The chaining of a CPU: whether it is on, the link that the next block
/// makes, and what it must agree with to make it.
struct Chaining {
    /// Linked jumps (H5) and the jump cache (H6).
    sites: bool,
    jumps: bool,
    /// Hits of the jump cache come back to the loop, which compares them
    /// with its own lookup (`VMLAB_HV_JIT_CHAIN=verify`).
    verify: bool,
    /// A miss of the jump cache is served from the thunk where it can be
    /// (card J10), unless `VMLAB_HV_JIT_SERVE` is `0`, `off` or `false`.
    serve: bool,
    /// The last instruction of a block that the loop ends itself is run
    /// from the thunk where it can, and the run goes on (card T3-D2),
    /// unless `VMLAB_HV_JIT_TERMINAL` is `0`, `off` or `false`. Only where
    /// `serve` is on.
    terminal: bool,
    /// The link that the next block makes, under the epoch and the count
    /// of changes of the MMU at the exit that left it (3b G8f).
    links: run::Links,
    /// The count of changes of the MMU that the jump cache holds entries
    /// of (`Mmu::jump_changes`).
    seen: u64,
}

/// What a run of compiled code did: the instructions that completed, why
/// it left before the end of its last block, the last instruction that the
/// loop runs, and the link that the next block makes.
struct Ran {
    count: u32,
    halt: Option<Halt>,
    terminal: Option<Trap>,
    pending: Option<Pending>,
}

/// Run compiled code from the block `first`, through every block that its
/// jumps and the jump cache reach. `None`: the budget did not hold the
/// first block, and nothing ran. With `replay`, the loads and stores are
/// served from it (K3).
///
/// # Safety
/// `first` is a block of the caches of the CPU whose code is current, and
/// every block that a linked jump or the jump cache reaches is alive (the
/// CPU unlinks a block before it drops it).
#[allow(clippy::too_many_arguments)]
unsafe fn run_chained<M: Memory>(
    first: *mut Compiled,
    entry: &jit::Entry,
    jit: &jit::Jit,
    lifter: &mut Translator,
    state: &mut State,
    memory: &mut M,
    side: &mut Side,
    budget: u64,
    counts: &mut JitCounts,
    replay: Option<&mut Replay>,
    seat: Option<&jit::seat::Seat>,
    lookup: Option<JumpLookup>,
) -> Option<Ran> {
    // SAFETY: the caller's promise.
    let context_el = unsafe { (*first).context.el };
    side.user = context_el == 0;
    let state_pointer: *mut State = state;
    let frame = lifter.run_frame.as_mut_ptr();
    // The count of a run is a `u32`: a run of more instructions counted
    // `u32::MAX` for them, so a flat image of more than 2^32 instructions
    // on one run lost the rest from its count (found by card J14).
    let budget = run::budget(budget);
    let mut env = Env {
        state: state_pointer,
        frame,
        memory,
        side,
        context: std::ptr::null_mut(),
        misses: 0,
        failed: None,
        stop: None,
        replay,
        lookup,
        served: 0,
        terminals: [0; TERMINAL_KINDS],
        trapped: [0; TERMINAL_KINDS],
        clears: 0,
        spaces: 0,
        epoch_left: 0,
        jit,
    };
    if std::mem::take(&mut env.side.parts_gone) {
        jit::serialize();
        jit.clear_jumps_shared();
        // SAFETY: the caller's promise. No code of the run started.
        unsafe { shared::forget_parts(env.lookup, jit) };
        env.clears += 1;
    }
    let thunk: jit::Thunk = if env.replay.is_some() {
        replay_thunk::<M>
    } else {
        thunk::<M>
    };
    let env_pointer = &raw mut env;
    let mut fresh = jit.context(budget, thunk, env_pointer.cast());
    // The tables of the fast TLB for the level of the blocks (H7). A replay
    // of K3 keeps the empty ones, so that every access comes to its thunk.
    if env.replay.is_none()
        && jit.memory() != jit::Memory::Thunk
        && let Some(fast) = env.side.mmu.fast()
    {
        let level = usize::from(context_el != 0);
        fresh.reads = fast.table(level, false);
        fresh.user_reads = fast.table(0, false);
        fresh.writes = fast.table(level, true);
        fresh.user_writes = fast.table(0, true);
    }
    // The CPU keeps its mailboxes while the code runs.
    if let Some((shootdown, _)) = &env.side.shootdown {
        fresh.waiters = shootdown.waiters();
    }
    // The context of a CPU of a machine is in its seat, where the other
    // threads kick it (H10c). Another run has it on the stack.
    let bind = |context| {
        // SAFETY: `env` lives to the end of the function, and nothing holds
        // a reference into it here.
        unsafe { (*env_pointer).context = context };
    };
    // SAFETY: `entry` is current and was compiled from `first`, whose frame
    // and register slots are as large as its shape names. While the code
    // runs, only it and the thunk touch the frames and the state, and the
    // thunk reaches them through `env` and the tag of the block alone.
    let entered = unsafe {
        run::enter(
            jit,
            first,
            entry,
            (&raw mut (*state_pointer).slots).cast(),
            frame,
            fresh,
            seat,
            bind,
        )
    };
    let failed = env.failed.take();
    let stop = env.stop.take();
    counts.jump_served += env.served;
    for kind in 0..TERMINAL_KINDS {
        counts.terminal_served[kind] += env.terminals[kind];
        counts.terminal_returns[kind] += env.trapped[kind];
        counts.returns_trapped += env.trapped[kind];
    }
    counts.shared_clears += env.clears;
    counts.shared_spaces += env.spaces;
    counts.terminal_epoch += env.epoch_left;
    // Every block head took its instructions from the budget, and gave them
    // back when they did not fit. A side exit of a superblock counts those
    // after it apart, in `refund` (J14).
    let taken = entered.taken;
    counts.chained += entered.chained;
    counts.jump_hits += entered.hits;
    counts.tlb_accesses += entered.accesses;
    counts.tlb_misses += env.misses;
    let pc = state.pc();
    // The context of now: that of the last block, or what its end left
    // (`Compiled::onward`).
    let pending = entered.pending(jit, pc, context_key(state.context));
    // SAFETY: the block that ran last stored it as it left, and it is
    // alive (above). Nothing else refers to it now.
    // Another CPU can run the same record: it is read only.
    let last = unsafe { &*entered.last };
    let ran = match entered.exit {
        Exit::Done => {
            // The exit of a block that the loop ends itself (H5c), else of
            // one whose next PC is a constant distance or that has no link.
            if let Some((_, trap)) = &last.terminal {
                counts.returns_terminal += 1;
                counts.terminal_returns[terminal_kind(trap)] += 1;
            } else {
                counts.returns_done += 1;
            }
            Ran {
                count: taken,
                halt: None,
                terminal: last.terminal.map(|(_, trap)| trap),
                pending: None,
            }
        }
        // The thunk ran the last instruction of `last` (card T3-D2): the
        // loop has nothing of it left to run.
        Exit::Trapped => Ran {
            count: taken,
            halt: None,
            terminal: None,
            pending: None,
        },
        Exit::Budget if taken == 0 => return None,
        // The run stopped at the head of `last`, which did not run: the PC
        // is its entry.
        Exit::Budget => {
            if entered.kicked {
                counts.returns_kicked += 1;
            } else {
                counts.returns_budget += 1;
            }
            Ran {
                count: taken,
                halt: None,
                terminal: None,
                pending: None,
            }
        }
        Exit::Verify | Exit::Lookup | Exit::Chain(_) => {
            if entered.exit == Exit::Lookup {
                counts.lookups += 1;
            } else if entered.exit != Exit::Verify {
                counts.unlinked += 1;
            }
            Ran {
                count: taken,
                halt: None,
                terminal: None,
                pending,
            }
        }
        Exit::Left(_) => {
            let (completed, halt) = match (failed, stop) {
                (Some((exit, failed)), _) => lifter.leave(last, state, exit, failed),
                (None, stop) => (
                    0,
                    Some(Halt::Stop(stop.unwrap_or_else(|| {
                        host("compiled code left the block without a reason")
                    }))),
                ),
            };
            // The head of `last` took all of its instructions.
            Ran {
                count: taken.saturating_sub(last.instructions) + completed,
                halt: ended(halt).0,
                terminal: None,
                pending: None,
            }
        }
    };
    counts.compiled_runs += 1;
    counts.compiled_instructions += u64::from(ran.count);
    Some(ran)
}

impl Body {
    /// The inline forms of a call of `flags::CONDITION`: its arguments are
    /// the kind, the two operands and the condition of the record, each one
    /// word. The JIT takes the forms only where the word of the condition
    /// is the constant that it holds now.
    fn lazy_condition(&self, call: &Call) -> Option<jit::LazyCondition> {
        let [kind, a, b, code] = call.args.as_slice() else {
            return None;
        };
        let [(result, _)] = call.results.as_slice() else {
            return None;
        };
        if !call.condition || [kind, a, b, code, result].iter().any(|place| place.wide) {
            return None;
        }
        let code_value = *self.frame.get(usize::from(code.slot))?;
        let condition = u8::try_from(code_value).ok().filter(|code| *code < 16)?;
        Some(jit::LazyCondition {
            kind: kind.slot,
            a: a.slot,
            b: b.slot,
            code: code.slot,
            code_value,
            result: result.slot,
            cases: std::borrow::Cow::Borrowed(crate::flags::host_forms_of(condition)),
        })
    }
}

impl Compiled {
    /// Run the compiled code of this block and of no other: the replay of
    /// K3 checks one block. Its head takes the whole budget, so the head of
    /// any block that its exit reaches leaves at once. `None`: the budget did
    /// not hold the block, and nothing ran. With `replay`, the loads and
    /// stores are served from it.
    #[allow(clippy::too_many_arguments)]
    fn run_code<M: Memory>(
        &self,
        entry: &jit::Entry,
        jit: &jit::Jit,
        lifter: &mut Translator,
        state: &mut State,
        memory: &mut M,
        side: &mut Side,
        budget: u64,
        replay: Option<&mut Replay>,
    ) -> Option<(u32, Option<Halt>)> {
        let budget = budget.min(u64::from(self.instructions));
        let mut counts = JitCounts::default();
        // SAFETY: the block is alive and current, and nothing else refers
        // to it during the call. Its exits reach only heads that leave.
        let ran = unsafe {
            run_chained(
                (&raw const *self).cast_mut(),
                entry,
                jit,
                lifter,
                state,
                memory,
                side,
                budget,
                &mut counts,
                replay,
                None,
                None,
            )
        };
        ran.map(|ran| (ran.count, ran.halt))
    }

    /// K3 (3e DESIGN.md): run the block in the interpreter with the log of
    /// accesses on, then its compiled code from the same entry state, with
    /// every load and store served from that log. The registers, the state
    /// and the way the block left must be the same. What the interpreter
    /// did is what the CPU keeps. A difference stops the CPU with the
    /// block, both states and the log.
    ///
    /// A block without an ordered helper call changes nothing of the state
    /// but its register slots, so only those are saved and compared, on
    /// the state of the CPU itself. A block with one runs its compiled code
    /// on a copy of the whole entry state.
    fn check<M: Memory>(
        &mut self,
        entry: &jit::Entry,
        jit: &jit::Jit,
        lifter: &mut Translator,
        state: &mut State,
        memory: &mut M,
        side: &mut Side,
    ) -> (u32, Option<Halt>) {
        let Some(mut kept) = self.kept.take() else {
            return (
                0,
                Some(Halt::Stop(host("K3: a block without its operations"))),
            );
        };
        let done = self.compare(&mut kept, entry, jit, lifter, state, memory, side);
        self.kept = Some(kept);
        done
    }

    /// `check` with the whole block as the interpreter runs it.
    #[allow(clippy::too_many_arguments)]
    fn compare<M: Memory>(
        &self,
        kept: &mut Body,
        entry: &jit::Entry,
        jit: &jit::Jit,
        lifter: &mut Translator,
        state: &mut State,
        memory: &mut M,
        side: &mut Side,
    ) -> (u32, Option<Halt>) {
        let ordered = kept
            .calls
            .iter()
            .any(|call| matches!(call.function, HelperFn::Ordered(_)));
        let entry_slots = state.slots;
        let mut whole = ordered.then(|| state.clone());
        let mut buffers = std::mem::take(&mut side.check);
        buffers.log.clear();
        buffers.outcomes.clear();
        let outer = side.log.replace(std::mem::take(&mut buffers.log));
        side.outcomes = Some(std::mem::take(&mut buffers.outcomes));
        side.user = self.context.el == 0;
        let ended = kept.run_ops(state, memory, side);
        let failed = match &ended {
            Err(Some((exit, failed))) => Some((*exit, failed.clone())),
            _ => None,
        };
        let expected = kept.end_run(state, ended);
        let log = side.log.take().unwrap_or_default();
        let outcomes = side.outcomes.take().unwrap_or_default();
        // A caller that keeps the accesses gets those of the interpreter.
        side.log = outer.map(|mut outer| {
            outer.extend_from_slice(&log);
            outer
        });
        buffers.frame.clear();
        buffers.frame.extend_from_slice(&kept.frame);
        // SAFETY: no code runs now, and nothing holds the frame.
        unsafe { self.frame_words(lifter.run_frame.as_mut_ptr()) }.fill(POISON);
        let exit = failed.as_ref().map(|(exit, _)| *exit);
        let mut replay = Replay {
            log,
            next: 0,
            outcomes,
            next_outcome: 0,
            ended: failed,
            left: None,
            difference: None,
        };
        // `slots` holds the entry slots, and then the interpreter's.
        let mut slots = entry_slots;
        let got = match &mut whole {
            Some(shadow) => {
                slots = state.slots;
                self.run_code(
                    entry,
                    jit,
                    lifter,
                    shadow,
                    memory,
                    side,
                    u64::MAX,
                    Some(&mut replay),
                )
            }
            None => {
                std::mem::swap(&mut state.slots, &mut slots);
                self.run_code(
                    entry,
                    jit,
                    lifter,
                    state,
                    memory,
                    side,
                    u64::MAX,
                    Some(&mut replay),
                )
            }
        };
        let interpreted_slots = &slots;
        let got = got.unwrap_or((0, Some(Halt::Stop(host("the budget of the replay")))));
        let compiled_slots = match &whole {
            Some(shadow) => &shadow.slots,
            None => &state.slots,
        };
        let mut differences = Vec::new();
        if let Some(difference) = replay.difference.take() {
            differences.push(difference);
        }
        if replay.next != replay.log.len() {
            differences.push(format!(
                "the compiled block made {} of the {} accesses of the interpreter",
                replay.next,
                replay.log.len()
            ));
        }
        if replay.next_outcome != replay.outcomes.len() {
            differences.push(format!(
                "the compiled block made {} of the {} exclusive stores of the interpreter",
                replay.next_outcome,
                replay.outcomes.len()
            ));
        }
        if replay.left.is_some() && replay.left != exit {
            differences.push(format!(
                "the compiled block left through the exit {:?}, the interpreter through {exit:?}",
                replay.left
            ));
        }
        if !same_end(&got, &expected) {
            differences.push(format!(
                "the compiled block ran {}, the interpreter {}",
                halt_text(&got),
                halt_text(&expected)
            ));
        }
        let agree = match &whole {
            Some(shadow) => *shadow == *state,
            None => {
                let flags = crate::state::slot::FLAGS_KIND..=crate::state::slot::FLAGS_B;
                let same = compiled_slots[..*flags.start()] == interpreted_slots[..*flags.start()]
                    && compiled_slots[*flags.end() + 1..] == interpreted_slots[*flags.end() + 1..];
                // NZCV as each lazy record gives it.
                let nzcv = |slots: &[u128; crate::state::slot::COUNT]| {
                    crate::flags::nzcv(
                        slots[crate::state::slot::FLAGS_KIND] as u8,
                        slots[crate::state::slot::FLAGS_A] as u64,
                        slots[crate::state::slot::FLAGS_B] as u64,
                    )
                };
                same && nzcv(compiled_slots) == nzcv(interpreted_slots)
            }
        };
        if !agree {
            differences.push("the states differ".to_string());
        }
        if differences.is_empty() {
            // The state of the CPU is the interpreter's from here on.
            if whole.is_none() {
                state.slots = slots;
            }
            side.check = CheckBuffers {
                log: replay.log,
                outcomes: replay.outcomes,
                frame: buffers.frame,
            };
            return expected;
        }
        let compiled_slots = whole.as_ref().map_or(state.slots, |shadow| shadow.slots);
        if whole.is_none() {
            state.slots = slots;
        }
        let mut before = whole.clone().unwrap_or_else(|| state.clone());
        before.slots = entry_slots;
        let compiled = whole.unwrap_or_else(|| {
            let mut compiled = state.clone();
            compiled.slots = compiled_slots;
            compiled
        });
        let report = kept.report(
            self,
            &before,
            state,
            &compiled,
            &replay,
            &differences,
            &buffers.frame,
        );
        (expected.0, Some(Halt::Stop(Stop::Host(report))))
    }
}

impl Body {
    /// The report of a difference that K3 found in the block `of`.
    #[cold]
    #[allow(clippy::too_many_arguments)]
    fn report(
        &self,
        of: &Compiled,
        before: &State,
        interpreted: &State,
        compiled: &State,
        replay: &Replay,
        differences: &[String],
        frame: &[u64],
    ) -> String {
        use std::fmt::Write;
        let mut text = format!(
            "K3: the compiled block at pc {:#x} (pa {:#x}, el{}, {} instructions, {} operations) differs from the interpreter: {}",
            before.pc(),
            of.phys,
            of.context.el,
            self.instructions,
            self.ops.len(),
            differences.join("; ")
        );
        let _ = write!(text, "\nslots (entry, interpreter, compiled):");
        for (index, ((entry, ours), theirs)) in before
            .slots
            .iter()
            .zip(&interpreted.slots)
            .zip(&compiled.slots)
            .enumerate()
        {
            if ours != theirs || entry != ours {
                let marker = if ours != theirs { " <-" } else { "" };
                let _ = write!(
                    text,
                    "\n  {index:3}: {entry:#x} {ours:#x} {theirs:#x}{marker}"
                );
            }
        }
        if interpreted.nzcv() != compiled.nzcv() {
            let _ = write!(
                text,
                "\nnzcv: the interpreter {:#x}, compiled {:#x}",
                interpreted.nzcv(),
                compiled.nzcv()
            );
        }
        if interpreted.system != compiled.system {
            let _ = write!(text, "\nthe system registers differ");
        }
        let _ = write!(text, "\naccesses of the interpreter:");
        for (index, access) in replay.log.iter().enumerate() {
            let _ = write!(text, "\n  {index}: {access:x?}");
        }
        let _ = write!(text, "\nexclusive stores: {:?}", replay.outcomes);
        let _ = write!(text, "\noperations (word: value of the interpreter):");
        for (index, op) in self.ops.iter().enumerate() {
            let value = frame.get(usize::from(op.dst)).copied().unwrap_or(0);
            let _ = write!(text, "\n  {index}: {op:?} = {value:#x}");
        }
        text
    }
}

/// What the JIT of a CPU did, for the bench rows and the debug log.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct JitCounts {
    /// Runs of compiled code that the loop entered, and the instructions
    /// that they ran, through every block that they chained to.
    pub compiled_runs: u64,
    /// The changes of PSTATE.PAN, and those that dropped the fast TLB (N1
    /// of phase-aarch64-v8x, `Mmu::set_pan`).
    pub pan_changes: u64,
    pub pan_drops: u64,
    pub compiled_instructions: u64,
    /// Runs of blocks in the interpreter while the JIT is on, and their
    /// instructions: blocks that the emitter refused (H2b), and blocks that
    /// the budget did not hold at their head.
    pub interpreted_runs: u64,
    pub interpreted_instructions: u64,
    /// The runs of `interpreted_runs` whose block the emitter refused. The
    /// others are those that the budget did not hold.
    pub refused_runs: u64,
    /// How the runs of compiled blocks ended: at the end of the block, at
    /// the head because of the budget (and then in the interpreter), with
    /// an exception of an instruction, with a store into translated code,
    /// and with a stop of the CPU.
    pub exits_end: u64,
    pub exits_budget: u64,
    pub exits_exception: u64,
    pub exits_retry: u64,
    pub exits_stop: u64,
    /// Runs that K3 checked (`VMLAB_HV_JIT_CHECK`), and their instructions.
    pub checked_runs: u64,
    pub checked_instructions: u64,
    /// Blocks compiled and refused, the bytes of code, the drops of the
    /// part of a full region written longest ago (`jit::region::PARTS`) and
    /// the host time of the compiles.
    pub compiled: u64,
    pub refused: u64,
    pub bytes: u64,
    pub resets: u64,
    pub compile_ns: u64,
    /// The compiles by cause (3e DESIGN.md J11): a block translated for the
    /// first time, a block whose code went with a drop of the region (H13c)
    /// or a change of how the code reaches memory, a block translated again
    /// after its code stamp failed (a write into its page, an epoch), and a
    /// block translated again after the store of the cache dropped it.
    pub compiles_first: u64,
    pub compiles_region: u64,
    pub compiles_invalidated: u64,
    pub compiles_evicted: u64,
    /// Drops of the region for a change of how the code reaches memory
    /// (`resets` counts those of a full region).
    pub memory_resets: u64,
    /// Blocks translated and the host time of the translations, as
    /// `Cpu::translations` and `Cpu::translation_ns`.
    pub translations: u64,
    pub translation_ns: u64,
    /// The joins of superblocks and their side exits, as `Cpu::joins` and
    /// `Cpu::side_exits` (3e DESIGN.md J14).
    pub joins: u64,
    pub side_exits: u64,
    /// The blocks that got code for the first time, and the bytes that
    /// their records take (`Compiled::heap_bytes`, card #3125): the mean
    /// size of a record.
    pub records: u64,
    pub record_bytes: u64,
    /// The blocks that were lifted again from the words of their records,
    /// for an exit or a compile that needs their operations (card #3125),
    /// and the host time of those lifts. They are not in `translations`.
    pub lifted_again: u64,
    pub lift_again_ns: u64,
    /// Comparisons compiled as the host flags that the next operation
    /// reads, and lazy conditions compiled inline (3e DESIGN.md H8).
    pub fused: u64,
    pub lazy: u64,
    /// Jumps compiled that can be linked, those whose displacement is not
    /// inside eight aligned bytes, and the bytes that the alignment added to
    /// the code (card #3130).
    pub linkable: u64,
    pub crossing: u64,
    pub padding: u64,
    /// The guest instructions of the blocks compiled, and the bytes of their
    /// hot code by part (`jit::HOT_PARTS`, card #3133).
    pub guest: u64,
    pub hot: [u64; jit::HOT_PARTS.len()],
    /// Compiled code counts its accesses, its jumps to the next block and its
    /// hits of the jump cache (`VMLAB_HV_JIT_COUNTS`, card #3133).
    pub counting: bool,
    /// The exits of compiled blocks to the next block (H5, H6): through a
    /// linked jump (`chained`, 0 unless `counting`), through a hit of the jump cache
    /// (`jump_hits`), and to the loop through a jump that is not linked
    /// yet (`unlinked`) or a miss of the jump cache (`lookups`). An exit
    /// to the loop for another reason (the last instruction that the loop
    /// runs, a fault, the budget) is in none of them.
    pub chained: u64,
    pub jump_hits: u64,
    pub unlinked: u64,
    pub lookups: u64,
    /// Misses of the jump cache that the thunk served with code, so that
    /// the run went on (card J10). They are not in `lookups`.
    pub jump_served: u64,
    /// The other returns to the loop after the end of a block (card J10):
    /// a block that the loop ends itself (H5c: a system instruction, an
    /// exception return, a call of the machine), a block that leaves with
    /// nothing to chain to, and a run that stopped at a block head with
    /// its budget spent, or kicked by another thread (H10c).
    pub returns_terminal: u64,
    pub returns_done: u64,
    /// The last instructions of blocks that the loop ends itself (H5c), by
    /// `terminal_kind` (card T3-D2): those after which the run returned to
    /// the loop (`returns_terminal` and `returns_trapped`), and those that
    /// the thunk ran with the run going on. `returns_trapped`: those that
    /// the thunk ran, after which the run left for want of a next block.
    pub terminal_returns: [u64; TERMINAL_KINDS],
    pub terminal_served: [u64; TERMINAL_KINDS],
    pub returns_trapped: u64,
    /// Clears and changes of the address space of the jump cache that the
    /// thunk made after a last instruction (card T3-D2): `clears` and the
    /// stats of the JIT hold them too.
    pub shared_clears: u64,
    pub shared_spaces: u64,
    pub returns_budget: u64,
    pub returns_kicked: u64,
    /// Changes of the translation that kept the jump cache whole
    /// (`Mmu::jump_changes`).
    pub jump_spaces: u64,
    /// Jumps linked and set back to their stubs, and entries of the jump
    /// cache filled.
    pub links: u64,
    pub unlinks: u64,
    pub fills: u64,
    /// Times the jump cache was emptied.
    pub clears: u64,
    /// The invalidations that dropped a part of the jump cache (card #2990).
    pub jump_drops: jit::JumpDrops,
    /// The fast TLB (H7): the inlined loads and stores of the blocks whose
    /// head ran, those that missed, and the fills and the flushes of
    /// everything. The hit rate is one less the misses over the accesses.
    /// A block that leaves before its end counts all of its accesses, which
    /// makes the rate a little higher than it is. The accesses are 0 unless
    /// `counting`.
    pub tlb_accesses: u64,
    pub tlb_misses: u64,
    pub tlb_fills: u64,
    pub tlb_flushes: u64,
    /// The searches of the write tables for a page that gets code, and the
    /// time of those and of the flushes (3e DESIGN.md J12).
    pub tlb_scans: u64,
    pub tlb_flush_ns: u64,
    /// What this CPU and the others of its machine told each other (J7).
    pub machine: MachineCounts,
    /// Why every link was unlinked (card #1284): a new epoch after a store
    /// of this CPU into its code (or code mail, or a translation that a
    /// write raced), a new epoch after the memory moved by a write that is
    /// not this CPU's; and the turns of the stores and the blocks whose place
    /// in them another block took, which unlink less. `terminal_epoch`:
    /// last instructions that the thunk left to the loop because the loop
    /// would start a new epoch there.
    pub epochs_written: u64,
    pub epochs_moved: u64,
    pub unlinks_dropped: u64,
    pub terminal_epoch: u64,
    /// The invalidation by page (macos-m1 card #3131). `epochs_written` and
    /// `epochs_moved` count its events too, which start no new epoch.
    /// `code_unlinks`: the links cut in all of those events, by page or
    /// whole. `code_mails` of `machine` counts the stores that caused them.
    pub code_unlinks: u64,
    /// The pages that a write ended in which this CPU had blocks, those
    /// blocks, and the events that had to look at every block again.
    pub pages_ended: u64,
    pub blocks_ended: u64,
    pub epochs_whole: u64,
    /// The blocks that ran once and went into no cache, because a write
    /// raced their translation or the memory gives their code no stamp.
    pub unpublished: u64,
    /// What the CPU did with the blocks that it shares with the others
    /// (macos-m1 card #3145).
    pub shared: SharedCounts,
}

/// Make the link that the run before left for `block`, whose code is
/// current: when the block is the one that its exit reached, in the same
/// context, the same epoch and the same translation (3e DESIGN.md H5, H6).
/// `pc` comes with the span of its mapping (`fetch_span`). `None`: no entry of
/// the jump cache is made.
fn make_link(
    jit: &mut jit::Jit,
    chaining: &mut Chaining,
    pending: Pending,
    block: &Compiled,
    (pc, span): (u64, Option<u8>),
    epoch: u64,
    mmu: u64,
) {
    let Some(to) = block.code else {
        return;
    };
    // Only an entry of the jump cache has a span.
    let span = match (span, &pending) {
        (Some(span), _) => span,
        (None, Pending::Lookup { .. }) => return,
        (None, _) => jit::SPAN_UNKNOWN,
    };
    let key = context_key(block.context);
    let marks = (epoch, mmu);
    if let Some(code) = chaining.links.link(jit, pending, &to, pc, key, marks, span)
        && chaining.links.mismatches <= 50
        && let Pending::Verify {
            pc: target,
            key: from_key,
            ..
        } = pending
    {
        let (left_epoch, left_mmu) = chaining.links.marks();
        eprintln!(
            "jit verify: the jump cache named {code:#x} for pc {target:#x} key {from_key:#x}; the loop runs {:#x} at pc {pc:#x} key {key:#x}, phys {:#x}, epoch {epoch}/{left_epoch}, mmu {mmu}/{left_mmu}/{}",
            to.address, block.phys, chaining.seen
        );
    }
}

impl JitCounts {
    /// Count the first compile of a block.
    fn origin(&mut self, origin: Origin) {
        match origin {
            Origin::First => self.compiles_first += 1,
            Origin::Invalidated => self.compiles_invalidated += 1,
            Origin::Evicted => self.compiles_evicted += 1,
        }
    }

    /// Count how a run of compiled code ended.
    fn exit(&mut self, halt: &Option<Halt>) {
        match halt {
            None => self.exits_end += 1,
            Some(Halt::Raise(_) | Halt::Taken) => self.exits_exception += 1,
            Some(Halt::Retry) => self.exits_retry += 1,
            Some(Halt::Stop(_)) => self.exits_stop += 1,
            Some(Halt::Branch) => self.exits_end += 1,
        }
    }
}

/// The JIT of a CPU, and how it runs.
struct JitRun<'a> {
    jit: &'a mut Option<jit::Jit>,
    counts: &'a mut JitCounts,
    /// K3 checks this many runs of each compiled block, 0 none.
    check: u32,
    /// Chaining of compiled blocks (3e DESIGN.md H5, H6).
    chaining: &'a mut Chaining,
    /// Where the context of the run is, for a kick from another thread.
    seat: &'a jit::seat::Seat,
    /// The blocks that a miss of the jump cache is served from (J10).
    blocks: *mut Cache,
    /// The lists that a compile hands to the emitter.
    buffers: &'a mut ShapeBuffers,
    /// The block that was lifted last, and what lifts another again.
    lifter: &'a mut Translator,
    /// What the thunk runs the last instruction of a block with (card
    /// T3-D2). Its `seen` is set here.
    terminal: Terminal,
}

/// Bring the jump cache up to date with the MMU, before a run of compiled
/// code. It holds the translations of the MMU as they were, in the address
/// space of each entry (`Mmu::jump_space`, for EL0 when `user`): a new table
/// base, a new ASID or new rights keep it (cards J10, #3048 and #3866), and an
/// invalidation that names pages or an ASID drops those entries (card #2990).
#[inline(always)]
fn sync_jumps(jit: &mut jit::Jit, chaining: &mut Chaining, side: &mut Side, user: bool) {
    let jumps = side.mmu.jump_changes();
    if chaining.seen != jumps {
        jit.hide_jumps();
        chaining.seen = jumps;
        side.mmu.forget_jumps();
    } else {
        drop_jumps(jit, &mut side.mmu);
    }
    jit.set_jump_space(side.mmu.jump_space(user));
}

/// Run `block` on its compiled code when the JIT is on and takes it, else
/// in the interpreter. A block of `blocks` (not `single`) makes the link
/// that `pending` asks for, and its exits chain.
///
/// # Safety
/// `block` is a block of the caches of the CPU, and nothing else refers to
/// it during the call. The blocks that its code reaches are alive.
#[allow(clippy::too_many_arguments)]
unsafe fn execute<M: Memory>(
    block: *mut Compiled,
    state: &mut State,
    memory: &mut M,
    side: &mut Side,
    run: JitRun,
    pending: Option<Pending>,
    epoch: u64,
    budget: u64,
    single: bool,
) -> Ran {
    let JitRun {
        jit,
        counts,
        check,
        chaining,
        seat,
        blocks,
        buffers,
        lifter,
        terminal,
    } = run;
    let Some(jit) = jit.as_mut() else {
        // SAFETY: the caller's promise.
        let (count, halt) = unsafe { lifter.interpret(&mut *block, state, memory, side) };
        let (halt, end) = ended(halt);
        // SAFETY: as above.
        let terminal = unsafe { (*block).terminal.map(|(_, trap)| trap) }.filter(|_| end);
        return Ran {
            count,
            halt,
            terminal,
            pending: None,
        };
    };
    let user = state.context.el == 0;
    sync_jumps(jit, chaining, side, user);
    let mmu = side.mmu.changes();
    // Inline over the fast TLB, and with every hit kept while the CPU keeps
    // its accesses (H7, K1). A change drops the code of the region.
    jit.set_memory(if side.mmu.fast().is_none() {
        jit::Memory::Thunk
    } else if side.log.is_some() {
        jit::Memory::Logged
    } else {
        jit::Memory::Inline
    });
    {
        // SAFETY: the caller's promise.
        let compiled = unsafe { &mut *block };
        if !compiled.refused && !compiled.code.is_some_and(|entry| jit.current(&entry)) {
            let again = compiled.code.is_some();
            if again {
                counts.compiles_region += 1;
            } else {
                counts.origin(compiled.origin);
            }
            if let Err(stop) = lifter.lift_again(compiled) {
                return Ran {
                    count: 0,
                    halt: Some(Halt::Stop(stop)),
                    terminal: None,
                    pending: None,
                };
            }
            compiled.compile_code(
                &lifter.lifted,
                &lifter.numbers,
                jit,
                buffers,
                state.pc(),
                chaining.sites && !single,
                chaining.jumps && !single,
                chaining.verify,
                chaining.serve,
                chaining.terminal && chaining.serve && !chaining.verify && !single,
            );
            if (check > 0 || compiled.refused) && compiled.kept.is_none() {
                compiled.kept = Some(lifter.lifted.keep());
            }
            if !again {
                counts.records += 1;
                counts.record_bytes += compiled.heap_bytes() as u64;
            }
        }
        if let Some(pending) = pending
            && !single
            && compiled.code.is_some_and(|entry| jit.current(&entry))
        {
            let pc = state.pc();
            let span = fetch_span(&mut side.mmu, pc, user);
            make_link(jit, chaining, pending, compiled, (pc, span), epoch, mmu);
        } else if !single && let Some(Pending::Verify { pc, key, code }) = pending {
            chaining.links.mismatches += 1;
            if chaining.links.mismatches <= 50 {
                eprintln!(
                    "jit verify: the jump cache named {code:#x} for pc {pc:#x} key {key:#x}; the loop runs a block without code at pc {:#x}, single {single}",
                    state.pc()
                );
            }
        }
        // K3 checks the first runs of each compiled block, one block at a
        // time.
        if let Some(entry) = compiled.code
            && jit.current(&entry)
            && run::check_due(compiled, check)
        {
            let (count, halt) = compiled.check(&entry, jit, lifter, state, memory, side);
            counts.checked_runs += 1;
            counts.checked_instructions += u64::from(count);
            counts.exit(&halt);
            let (halt, end) = ended(halt);
            return Ran {
                count,
                halt,
                terminal: compiled.terminal.map(|(_, trap)| trap).filter(|_| end),
                pending: None,
            };
        }
    }
    // SAFETY: as above.
    let code = unsafe { (*block).code }.filter(|entry| jit.current(entry));
    if let Some(entry) = code {
        let served = (counts.shared_clears, counts.shared_spaces);
        let terminal = chaining.terminal.then_some(Terminal {
            seen: &raw mut chaining.seen,
            ..terminal
        });
        // SAFETY: the caller's promise, and the CPU unlinks a block before
        // it drops it.
        let ran = unsafe {
            run_chained(
                block,
                &entry,
                jit,
                lifter,
                state,
                memory,
                side,
                budget,
                counts,
                None,
                Some(seat),
                (chaining.serve && !chaining.verify && !single).then_some(JumpLookup {
                    blocks,
                    shared: std::ptr::null(),
                    jit: &raw const *jit,
                    epoch,
                    changes: mmu,
                    check,
                    terminal,
                }),
            )
        };
        jit.count_shared(
            counts.shared_clears - served.0,
            counts.shared_spaces - served.1,
        );
        if let Some(ran) = ran {
            counts.exit(&ran.halt);
            return ran;
        }
        counts.exits_budget += 1;
    } else {
        counts.refused_runs += 1;
    }
    // SAFETY: the caller's promise.
    let compiled = unsafe { &mut *block };
    let (count, halt) = lifter.interpret(compiled, state, memory, side);
    counts.interpreted_runs += 1;
    counts.interpreted_instructions += u64::from(count);
    let (halt, end) = ended(halt);
    Ran {
        count,
        halt,
        terminal: compiled.terminal.map(|(_, trap)| trap).filter(|_| end),
        pending: None,
    }
}

/// What `VMLAB_HV_JIT_CHAIN` leaves on of chaining (3e DESIGN.md J4, R3:
/// the switch for a bisect): linked jumps and the jump cache. `0`, `off`
/// and `false` turn both off, `sites` leaves only the linked jumps, `jumps`
/// only the jump cache, and anything else, or nothing, both.
pub fn chaining_from_environment() -> (bool, bool) {
    match std::env::var("VMLAB_HV_JIT_CHAIN").as_deref() {
        Ok("0" | "off" | "false") => (false, false),
        Ok("sites") => (true, false),
        Ok("jumps") => (false, true),
        _ => (true, true),
    }
}

/// Whether the switch `name` of the environment is on: `1`, `on` or
/// `true`.
fn switch(name: &str) -> bool {
    matches!(std::env::var(name).as_deref(), Ok("1" | "on" | "true"))
}

/// Whether `VMLAB_HV_JIT` asks for the JIT by name: `1`, `on` or `true`.
/// `VMLAB_HV_JIT_CHECK` asks for it too. A bare `Cpu::new`, as the tests and
/// the tools of this crate build one, starts the JIT only when asked, so
/// that a test of the interpreter stays one (3e DESIGN.md H2a).
/// Whether `VMLAB_HV_JIT_SUPER` leaves superblocks on (3e DESIGN.md J14):
/// `0`, `off` and `false` turn them off, anything else, or nothing, leaves
/// them on.
pub fn superblocks_from_environment() -> bool {
    !matches!(
        std::env::var("VMLAB_HV_JIT_SUPER").as_deref(),
        Ok("0" | "off" | "false")
    )
}

/// Whether a write into translated code ends the blocks of its page alone
/// (macos-m1 card #3131): on unless `VMLAB_HV_JIT_PAGES` is `0`, `off` or
/// `false`. Off, it starts a new epoch, which cuts every link.
pub fn pages_from_environment() -> bool {
    !matches!(
        std::env::var("VMLAB_HV_JIT_PAGES").as_deref(),
        Ok("0" | "off" | "false")
    )
}

/// Which machines have one store and one region of compiled code for all of
/// their CPUs (macos-m1 card #3145).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sharing {
    /// None: each CPU has its own.
    Off,
    /// Those with CPUs of the model `apple-m1`. The default (card #3201).
    #[default]
    Apple,
    /// The `virt` machine too: for the checks of the store on another guest.
    All,
}

impl Sharing {
    /// What the value of `VMLAB_HV_JIT_SHARED` asks for: `0`, `off` or `false`
    /// for `Off`, `all` for `All`, and anything else, or none, the default.
    fn of(value: Option<&str>) -> Self {
        match value {
            Some("0" | "off" | "false") => Self::Off,
            Some("all") => Self::All,
            _ => Self::default(),
        }
    }
}

/// What `VMLAB_HV_JIT_SHARED` asks for (`Sharing::of`).
pub fn sharing_from_environment() -> Sharing {
    Sharing::of(std::env::var("VMLAB_HV_JIT_SHARED").ok().as_deref())
}

pub fn jit_from_environment() -> bool {
    switch("VMLAB_HV_JIT") || jit_check_from_environment()
}

/// Whether the CPU of a machine runs the JIT (3e DESIGN.md T1, Q2, card
/// J8): on by default, and off only when `VMLAB_HV_JIT` is `0`, `off` or
/// `false` (H2e). `VMLAB_HV_JIT_CHECK` turns it on whatever
/// `VMLAB_HV_JIT` says.
pub fn machine_jit_from_environment() -> bool {
    !matches!(
        std::env::var("VMLAB_HV_JIT").as_deref(),
        Ok("0" | "off" | "false")
    ) || jit_check_from_environment()
}

/// Whether `VMLAB_HV_JIT_CHECK` turns K3 on: every compiled block is
/// checked against the interpreter as it runs (3e DESIGN.md K3).
pub fn jit_check_from_environment() -> bool {
    switch("VMLAB_HV_JIT_CHECK")
}

/// The runs of each compiled block that K3 checks:
/// `VMLAB_HV_JIT_CHECK_RUNS=<n>`, or every run.
pub fn jit_check_runs_from_environment() -> u32 {
    std::env::var("VMLAB_HV_JIT_CHECK_RUNS")
        .ok()
        .and_then(|runs| runs.parse::<u32>().ok())
        .filter(|runs| *runs > 0)
        .unwrap_or(u32::MAX)
}

/// Whether `VMLAB_HV_JIT_PERF_MAP` asks for the perf map of the compiled
/// blocks, `/tmp/perf-<pid>.map` (3e DESIGN.md H13e).
pub fn jit_perf_map_from_environment() -> bool {
    switch("VMLAB_HV_JIT_PERF_MAP")
}

/// Whether the JIT keeps the flags in host flags (3e DESIGN.md H8, card J5):
/// on unless `VMLAB_HV_JIT_FLAGS` is `0`, `off` or `false`. Off, it compiles
/// every comparison and lazy condition as card J1 did, for a measurement
/// before and after.
pub fn host_flags_from_environment() -> bool {
    !matches!(
        std::env::var("VMLAB_HV_JIT_FLAGS").as_deref(),
        Ok("0" | "off" | "false")
    )
}

/// The links that a CPU cuts after a turn of its store, each time that it
/// looks a block up in the loop.
const UNLINKS: usize = 64;

/// The translated blocks of a CPU: an entry for each code address, picked
/// by the low bits of the physical address, and a store of the blocks that
/// lost their entry to other code. A kernel and its programs run more code than the entries
/// cover, so without the store the same blocks were translated again and
/// again (card C13).
///
/// The store has two generations. A block that loses its entry goes into
/// the young one. When the young one holds `SPARE_BYTES` it becomes the old
/// one, and the old one is dropped. A block that is taken back from either
/// returns to its entry. So the blocks that were used since the last turn
/// stay, and those that were not go: emptying the whole store when it was
/// full threw away the code of the running programs with the rest, and a
/// boot of Debian translated three times out of four what it had
/// translated before.
///
/// A generation that is dropped is freed a little at a time, by the blocks
/// that go into the store after it (`free_retired`). Freeing 256 MiB of
/// small blocks at once took 50 to 100 ms inside the run loop, and every
/// other CPU that broadcast a `TLBI` then waited for it: macOS panics when a
/// spinlock is held for 125 ms (card #2923). Until a block of it is freed, a
/// link that was made before the turn may still lead to it: it is whole, and
/// its code is right, since a new epoch cuts every link. The CPU cuts every
/// link to a block before it frees it (`Cpu::unlink_dropped`), so the cache
/// hands it the blocks that it drops (`left`, `replaced`).
struct Cache {
    entries: Vec<Option<BlockBox>>,
    /// The blocks of each physical page, by the address of their box: every
    /// one that `add` took and that is not freed yet, wherever it is
    /// (macos-m1 card #3131, I1). A page whose code ended is not in it.
    pages: FastMap<u64, Vec<usize>>,
    young: SplitMap<BlockKey, BlockBox>,
    old: SplitMap<BlockKey, BlockBox>,
    /// The heap bytes of the blocks in `young`.
    young_bytes: usize,
    /// The generation that was dropped last, as far as it is not freed yet.
    /// No lookup finds a block of it.
    retired: Option<SplitIter<BlockKey, BlockBox>>,
    /// The bound of `young_bytes`: `SPARE_BYTES`, or less in a test.
    spare_bytes: usize,
    /// The store turned since the CPU last looked.
    turned: bool,
    /// The blocks that were dropped since the CPU last looked, for it to
    /// unlink and free: those of the retired generation, and those whose
    /// place in the store another block of the same code took. They stay in
    /// their boxes: compiled code holds the address of its block, and may
    /// still be linked to until the CPU unlinks it.
    left: Vec<BlockBox>,
    replaced: Vec<BlockBox>,
}

/// A block of the store: the physical address of its code and the context
/// it was lifted for. A block computes every address from the PC at its
/// entry (`Builder::code_address`), so it serves its code at any virtual
/// address: a library that two programs map at two places is translated
/// once.
type BlockKey = (u64, Context);

impl Cache {
    fn new() -> Self {
        let mut entries = Vec::new();
        entries.resize_with(CACHE_ENTRIES, || None);
        Self {
            entries,
            pages: FastMap::default(),
            young: SplitMap::default(),
            old: SplitMap::default(),
            young_bytes: 0,
            retired: None,
            spare_bytes: SPARE_BYTES,
            turned: false,
            left: Vec::new(),
            replaced: Vec::new(),
        }
    }

    /// The entry of the code at the physical address `phys`. One block
    /// serves the code at every virtual address that maps it, so the entry
    /// is picked by where the code is, not by the PC. The bits above the
    /// low ones fold in, so that code at the same offsets of distant pages
    /// meets less.
    #[inline(always)]
    fn index(phys: u64) -> usize {
        ((phys >> 2) ^ (phys >> 22) ^ (phys >> 44)) as usize & (CACHE_ENTRIES - 1)
    }

    /// Put the new block `block` in the entry at `index`, and into the list
    /// of its page.
    fn add(&mut self, index: usize, block: BlockBox) {
        self.pages
            .entry(block.phys >> 12)
            .or_default()
            .push(&raw const *block as usize);
        self.put(index, block);
    }

    /// Take `block`, which is freed next, out of the list of its page.
    fn unlist(pages: &mut FastMap<u64, Vec<usize>>, block: &Compiled) {
        let page = block.phys >> 12;
        let Some(blocks) = pages.get_mut(&page) else {
            return;
        };
        if let Some(at) = blocks
            .iter()
            .position(|at| *at == &raw const *block as usize)
        {
            blocks.swap_remove(at);
            if blocks.is_empty() {
                pages.remove(&page);
            }
        }
    }

    /// Take the block at the address `at`, of `key`, out of the entries or
    /// the store, so that no lookup finds it. `None`: no lookup found it
    /// before, and it waits to be freed (`retired`, `left`, `replaced`).
    fn take_out(&mut self, at: usize, key: &BlockKey) -> Option<BlockBox> {
        let is = |block: &Compiled| &raw const *block as usize == at;
        let entry = &mut self.entries[Self::index(key.0)];
        if entry.as_deref().is_some_and(is) {
            return entry.take();
        }
        if self.young.get(key).is_some_and(|block| is(block)) {
            let block = self.young.remove(key)?;
            self.young_bytes = self.young_bytes.saturating_sub(block.heap_bytes());
            return Some(block);
        }
        if self.old.get(key).is_some_and(|block| is(block)) {
            return self.old.remove(key);
        }
        None
    }

    /// Put `block` in the entry at `index`, and keep the block that was
    /// there in the store.
    fn put(&mut self, index: usize, block: BlockBox) {
        if let Some(old) = self.entries[index].replace(block) {
            self.keep(old);
        }
    }

    fn keep(&mut self, block: BlockBox) {
        let bytes = block.heap_bytes();
        if self.young_bytes + bytes > self.spare_bytes {
            self.turned = true;
            // Nothing is left of the generation before (`free_retired`).
            self.left.extend(
                self.retired
                    .take()
                    .into_iter()
                    .flatten()
                    .map(|(_, block)| block),
            );
            let old = std::mem::replace(&mut self.old, std::mem::take(&mut self.young));
            self.retired = Some(old.into_iter());
            self.young_bytes = 0;
        }
        self.free_retired(2 * bytes);
        self.young_bytes += bytes;
        let key = (block.phys, block.context);
        if let Some(replaced) = self.young.insert(key, block) {
            self.young_bytes = self.young_bytes.saturating_sub(replaced.heap_bytes());
            self.replaced.push(replaced);
        }
    }

    /// Give the CPU blocks of the retired generation to free, `bytes` of
    /// them (`left`). Each block that the store takes frees twice its own
    /// size, so a retired generation is gone when the young one is half
    /// full, before the next one retires.
    fn free_retired(&mut self, bytes: usize) {
        let Some(retired) = &mut self.retired else {
            return;
        };
        let mut freed = 0;
        while freed < bytes {
            let Some((_, block)) = retired.next() else {
                self.retired = None;
                return;
            };
            freed += block.heap_bytes();
            self.left.push(block);
        }
    }

    /// Bring the block of the code at `phys` in `context` back from the
    /// store into the entry at `index`, when the store has it. Whether it
    /// still holds the code of the memory is for the caller to check.
    fn revive(&mut self, index: usize, phys: u64, context: Context) -> bool {
        let key = (phys, context);
        let block = match self.young.remove(&key) {
            Some(block) => {
                self.young_bytes = self.young_bytes.saturating_sub(block.heap_bytes());
                block
            }
            None => match self.old.remove(&key) {
                Some(block) => block,
                None => return false,
            },
        };
        self.put(index, block);
        true
    }
}

/// A block of the loop is the tag of its code for the guest-free run loop
/// (3b DESIGN.md G8f).
impl run::Block for Compiled {
    #[inline(always)]
    fn code(&self) -> Option<jit::Entry> {
        self.code
    }

    #[inline(always)]
    fn checks(&mut self) -> &mut u32 {
        &mut self.checks
    }
}

/// The entries of the cache as a miss of the jump cache looks in them
/// (card J10): the block of the physical address and the context in its
/// entry, seen in the epoch of the run, with no check of K3 left.
struct Seen<'a> {
    cache: &'a Cache,
    epoch: u64,
    check: u32,
}

impl run::Store for Seen<'_> {
    type Key = BlockKey;
    type Block = Compiled;

    #[inline(always)]
    fn current(&self, &(phys, context): &BlockKey) -> Option<&Compiled> {
        self.cache.entries[Cache::index(phys)]
            .as_deref()
            .filter(|block| {
                block.phys == phys
                    && block.context == context
                    && block.epoch == self.epoch
                    && block.checks >= self.check
            })
    }
}

/// The interrupt lines of a CPU as levels that other threads set: the
/// interrupt controller of a machine, from the thread of a device or from
/// an access of this CPU to the controller. A CPU that has them reads them
/// before every block, so that a line that falls (the guest acknowledged
/// the interrupt) is not taken again.
///
/// The seat is where the compiled code of the CPU keeps its context: a line
/// that rises kicks it (3e DESIGN.md H10c), so that a run of chained code
/// leaves at its next block head, and so does `leave`.
#[derive(Debug, Default)]
pub struct Lines {
    pub irq: std::sync::atomic::AtomicBool,
    pub fiq: std::sync::atomic::AtomicBool,
    /// An SError that the machine raised (phase asahi N29, card Z22): the
    /// CPU moves it into `State::serror` before the next block and clears
    /// it here. An event, not a level.
    pub serror: std::sync::atomic::AtomicBool,
    pub seat: std::sync::Arc<jit::seat::Seat>,
    /// The owner wants `run` to end at the next block: a pause or a
    /// snapshot. `run` clears it when it ends there.
    pub leave: std::sync::atomic::AtomicBool,
}

impl Lines {
    /// Make a run of compiled code leave at its next block head.
    pub fn kick(&self) {
        self.seat.kick();
    }

    /// Make `run` return at the next block.
    pub fn leave(&self) {
        self.leave.store(true, std::sync::atomic::Ordering::SeqCst);
        self.seat.kick();
    }
}

/// One CPU on a memory.
pub struct Cpu<M> {
    pub state: State,
    pub memory: M,
    /// The two interrupt lines of the core (DESIGN.md F3, A6). A machine
    /// drives them from its interrupt controller. They are levels.
    pub irq: bool,
    pub fiq: bool,
    /// The lines of a machine, which `irq` and `fiq` follow before every
    /// block. With them, `run` also returns after a block that wrote a
    /// register of a timer, so that the machine moves the output lines of
    /// the timers at once.
    pub lines: Option<std::sync::Arc<Lines>>,
    /// A register of a timer was written in the block that ran last.
    timer_written: bool,
    /// Where the system counter comes from.
    pub clock: Clock,
    pub hooks: Hooks,
    /// The last exception or interrupt that `step` or `run` took. `step`
    /// clears it first.
    pub taken: Option<Taken>,
    /// Exceptions and interrupts taken since the CPU was made.
    pub exceptions: u64,
    /// Instructions that have run since the CPU was made. An instruction
    /// that takes an exception counts.
    pub instructions: u64,
    /// Blocks translated since the CPU was made.
    pub translations: u64,
    /// The `genter` and `gexit` that ran since the CPU was made, and the
    /// flushes of the whole TLB that they caused (phase macos-m1, card MC6,
    /// MR5). The TLB keeps entries for each guarded state (`Mmu::sync`, card
    /// #2916), so none is expected.
    pub gxf_entries: u64,
    pub gxf_exits: u64,
    pub gxf_flushes: u64,
    /// The `wkdmc` and `wkdmd` that ran to their end since the CPU was made
    /// (card #3485), and those of them that found a page that does not get
    /// smaller or wrong data.
    pub pages_compressed: u64,
    pub pages_expanded: u64,
    pub pages_refused: u64,
    /// The host time that the translations took, in nanoseconds.
    pub translation_ns: u64,
    /// The blocks that the CPU translated, by the physical address and the
    /// key of the context, with 1 << 32 for a block of one instruction: a
    /// block that is translated again is told from a first one (3e
    /// DESIGN.md J11).
    translated: SplitMap<(u64, u64), ()>,
    /// Enabled by the owner for an instrumented boot.
    pub block_counts: Option<BlockCounts>,
    /// What the guest asked for that the CPU does not have, each once. The
    /// owner of the CPU writes it to its log.
    pub unknown: std::collections::BTreeSet<Unknown>,
    /// The mailboxes of the machine's CPUs and the index of this one: a
    /// TLB maintenance operation of the Inner Shareable domain reaches the
    /// others through them. `None`: the CPU is alone.
    pub shootdown: Option<(std::sync::Arc<crate::shootdown::Shootdown>, usize)>,
    /// The seat of the compiled code of a CPU without `lines`, whose seat
    /// it is otherwise.
    seat: std::sync::Arc<jit::seat::Seat>,
    /// The seat that the mailbox of `shootdown` was given last: `run` gives
    /// it again only when it changed, and takes no lock otherwise (#1217).
    seated: Option<std::sync::Arc<jit::seat::Seat>>,
    /// The next translation runs inside the run loop (`translate_away`).
    translate_in_loop: bool,
    /// The speed of the CPU in its run loop, in instructions per 1,024 ticks
    /// of the counter, for the budget of a run of compiled code before the
    /// deadline of its timer (`chain_budget`). 0: not measured yet.
    rate: u64,
    /// The run loop of a test reads its counter from the instructions that
    /// have run, this many a tick, and not from `clock`.
    #[cfg(test)]
    instructions_per_tick: Option<u64>,
    blocks: Cache,
    /// The store that the CPU shares with the other CPUs of its machine, in
    /// place of `blocks` (`share_code`, macos-m1 card #3145).
    shared: Option<Member>,
    /// Blocks of one instruction, for `step` and for the end of a budget.
    singles: Cache,
    /// The write generation of the memory at the last check of the caches.
    generation: u64,
    /// `Memory::own_generation` at that check.
    own_generation: u64,
    /// `Memory::code_ends` at that check (card #1284).
    code_ends: u64,
    /// The memory that `code_ends` is of (`Memory::host_mapping`), and the
    /// pages of the last event (`end_pages`), a buffer.
    code_memory: Option<(u64, u64)>,
    ended_pages: Vec<u64>,
    /// A block whose epoch is this one is known to hold the code that the
    /// memory holds.
    epoch: u64,
    side: Side,
    /// The JIT, when it is on (3e DESIGN.md J1).
    jit: Option<jit::Jit>,
    jit_counts: JitCounts,
    /// K3 checks the compiled blocks (`set_jit_check`): the first
    /// `jit_check_runs` runs of each.
    jit_check: bool,
    jit_check_runs: u32,
    /// The JIT names its blocks in the perf map.
    jit_perf_map: bool,
    /// The bytes of the code region of the JIT (`set_code_bytes`).
    code_bytes: usize,
    /// Why the JIT that `VMLAB_HV_JIT` asked for could not start. The owner
    /// of the CPU writes it to its log.
    pub jit_error: Option<String>,
    /// Chaining of compiled blocks (3e DESIGN.md H5, H6).
    chaining: Chaining,
    /// The lists that a compile hands to the emitter (3e DESIGN.md J11).
    shape_buffers: ShapeBuffers,
    /// The buffers of a translation (3e DESIGN.md J11).
    translator: Translator,
    /// Superblocks (3e DESIGN.md J14): while the JIT is on, a block goes on
    /// at the target of a direct branch in its page. `VMLAB_HV_JIT_SUPER`
    /// `0`, `off` or `false` turns them off.
    superblocks: bool,
    /// The joins that the translations made, and those of them with a side
    /// exit (J14).
    pub joins: u64,
    pub side_exits: u64,
    /// The guest trace (`crate::trace`, card MC6b), while it is on.
    trace: Option<Box<crate::trace::Trace>>,
    /// The switches of chaining and superblocks that the trace turned off,
    /// to turn back on with it: `sites`, `jumps`, `serve`, `terminal` and
    /// `superblocks`.
    traced: Option<[bool; 5]>,
}

/// The words of a frame: every one that a `Slot` names. The host gives
/// memory for those that a block has used.
const FRAME_WORDS: usize = 1 << Slot::BITS;

/// The most side exits of a superblock: each is a jump that can be linked,
/// beside the two of the end of the block (3e DESIGN.md J14).
const SIDE_EXITS: usize = jit::SITES - 2;

/// The bytes that `DC ZVA` zeroes: DCZID_EL0.BS is 4, which is 16 words.
pub const ZERO_BLOCK: usize = 64;

/// The most instructions of one run of compiled code on a CPU of a machine
/// (3e DESIGN.md H10, card #1217). A line that rises, mail and a pause kick
/// the run, which leaves at its next block head: this bounds only a kick
/// that was lost (`vmlab_hv_tcg_jit::seat`). 30 to 130 us at the speeds of
/// T3.
const CHAIN_SLICE: u64 = 1 << 16;

/// The least instructions of one run of compiled code on a CPU of a machine
/// whose timer is armed: the run near the deadline, and every run before
/// the CPU has measured its speed (#1217). 4,096 was the slice of every run
/// before.
const CHAIN_NEAR: u64 = 4096;

/// The budget of one run of compiled code on a CPU of a machine (#1217):
/// half of the instructions that `rate` (instructions per 1,024 ticks of
/// the counter) runs in the `ticks` up to the deadline of its timer, at
/// least `CHAIN_NEAR` and at most `CHAIN_SLICE`. Without a deadline only a
/// write of a timer register arms one, and that ends the run. Half: the
/// speed of a run is not that of the runs before it, so the loop reads the
/// clock again before the deadline and a run past it is at most
/// `CHAIN_NEAR` long.
fn chain_budget(ticks: Option<u64>, rate: u64) -> u64 {
    let Some(ticks) = ticks else {
        return CHAIN_SLICE;
    };
    if rate == 0 {
        return CHAIN_NEAR;
    }
    let instructions = u128::from(ticks) * u128::from(rate) / 1024 / 2;
    instructions.clamp(u128::from(CHAIN_NEAR), u128::from(CHAIN_SLICE)) as u64
}

/// The speed of a CPU, in instructions per 1,024 ticks of the counter, after
/// `instructions` ran in `ticks` and the speed before was `rate` (0: none
/// yet). The mean moves a quarter of the way to each new measure.
fn learn_rate(rate: u64, instructions: u64, ticks: u64) -> u64 {
    if ticks == 0 {
        return rate;
    }
    let measured =
        (u128::from(instructions) * 1024 / u128::from(ticks)).min(u128::from(u64::MAX >> 2)) as u64;
    if rate == 0 {
        measured
    } else {
        (rate * 3 + measured) / 4
    }
}

/// The most entries of `Cpu::unknown`. A guest that walks an encoding space
/// must not fill the memory of the host.
const UNKNOWN_ENTRIES: usize = 4096;

impl<M: Memory> Cpu<M> {
    pub fn new(memory: M, state: State) -> Self {
        let generation = memory.generation();
        let own_generation = memory.own_generation().unwrap_or(0);
        let code_ends = memory.code_ends().unwrap_or(0);
        let mut side = Side::new(&state);
        side.by_page = pages_from_environment() && memory.code_ends().is_some();
        let code_memory = memory.host_mapping();
        let mut cpu = Self {
            state,
            memory,
            irq: false,
            fiq: false,
            lines: None,
            timer_written: false,
            clock: Clock::Manual(0),
            hooks: Hooks::default(),
            taken: None,
            exceptions: 0,
            instructions: 0,
            translations: 0,
            gxf_entries: 0,
            gxf_exits: 0,
            gxf_flushes: 0,
            pages_compressed: 0,
            pages_expanded: 0,
            pages_refused: 0,
            translation_ns: 0,
            translated: SplitMap::default(),
            block_counts: None,
            unknown: std::collections::BTreeSet::new(),
            shootdown: None,
            seat: Default::default(),
            seated: None,
            translate_in_loop: false,
            rate: 0,
            #[cfg(test)]
            instructions_per_tick: None,
            blocks: Cache::new(),
            shared: None,
            singles: Cache::new(),
            generation,
            own_generation,
            code_ends,
            code_memory,
            ended_pages: Vec::new(),
            epoch: 1,
            side,
            jit: None,
            jit_counts: JitCounts::default(),
            jit_check: false,
            jit_check_runs: jit_check_runs_from_environment(),
            jit_perf_map: jit_perf_map_from_environment(),
            code_bytes: jit::REGION_BYTES,
            jit_error: None,
            chaining: Chaining {
                sites: chaining_from_environment().0,
                jumps: chaining_from_environment().1,
                verify: matches!(std::env::var("VMLAB_HV_JIT_CHAIN").as_deref(), Ok("verify")),
                serve: !matches!(
                    std::env::var("VMLAB_HV_JIT_SERVE").as_deref(),
                    Ok("0" | "off" | "false")
                ),
                terminal: !matches!(
                    std::env::var("VMLAB_HV_JIT_TERMINAL").as_deref(),
                    Ok("0" | "off" | "false")
                ),
                links: run::Links::default(),
                seen: 0,
            },
            shape_buffers: ShapeBuffers::default(),
            translator: Translator::default(),
            superblocks: superblocks_from_environment(),
            trace: None,
            traced: None,
            joins: 0,
            side_exits: 0,
        };
        let started = if jit_check_from_environment() {
            cpu.set_jit_check(true)
        } else if jit_from_environment() {
            cpu.set_jit(true)
        } else {
            Ok(())
        };
        if let Err(error) = started {
            cpu.jit_error = Some(error.to_string());
        }
        cpu
    }

    /// Turn the JIT on or off. On: every block runs as compiled code where
    /// the emitter takes it. Off: the code region is dropped.
    pub fn set_jit(&mut self, on: bool) -> std::io::Result<()> {
        if on == self.jit.is_some() {
            return Ok(());
        }
        // The blocks made for the one have no use for the other: the
        // interpreter keeps every operation, and compiled code what its
        // record holds.
        self.shared = None;
        self.side.store = None;
        self.unlink_all();
        self.blocks = Cache::new();
        self.singles = Cache::new();
        self.translator.forget();
        if on && self.translator.run_frame.is_empty() {
            self.translator.run_frame = vec![0; FRAME_WORDS];
        }
        self.jit = if on { Some(self.own_jit()?) } else { None };
        self.side.mmu.set_fast(on);
        self.chaining.links.forget();
        Ok(())
    }

    /// A JIT with a region of its own.
    fn own_jit(&self) -> std::io::Result<jit::Jit> {
        let mut jit = jit::Jit::with_capacity(self.code_bytes)?;
        jit.spread_jump_spaces();
        jit.host_flags = host_flags_from_environment();
        jit.set_perf_map(self.jit_perf_map)?;
        Ok(jit)
    }

    /// Give the JIT a code region of `bytes` instead of
    /// `jit::REGION_BYTES`, for a guest that runs more code than that holds
    /// (card #2980). The code compiled so far is dropped. After an error the
    /// CPU runs the interpreter.
    pub fn set_code_bytes(&mut self, bytes: usize) -> std::io::Result<()> {
        self.code_bytes = bytes;
        if self.jit.is_some() {
            self.set_jit(false)?;
            self.set_jit(true)?;
        }
        Ok(())
    }

    pub fn jit_enabled(&self) -> bool {
        self.jit.is_some()
    }

    /// Turn superblocks on or off for the blocks translated from now on
    /// (3e DESIGN.md J14). They are made only while the JIT is on.
    pub fn set_superblocks(&mut self, on: bool) {
        self.superblocks = on;
    }

    /// Turn the invalidation by page on or off (macos-m1 card #3131), as
    /// `VMLAB_HV_JIT_PAGES` does. It stays off where the memory does not name
    /// the pages that a write ended.
    pub fn set_code_pages(&mut self, on: bool) {
        self.side.by_page = on && self.memory.code_ends().is_some();
        self.side.own_pages.clear();
        // Every block is looked at again at the next check, under the rule
        // of now.
        self.code_memory = None;
        self.side.code_written = true;
    }

    pub fn superblocks_enabled(&self) -> bool {
        self.superblocks
    }

    /// Turn the chaining of compiled blocks on or off (3e DESIGN.md J4, a
    /// switch for a bisect). The code compiled so far is dropped, so that
    /// every block is compiled again with its exits as the switch says.
    pub fn set_chaining(&mut self, on: bool) -> std::io::Result<()> {
        if (on, on) == (self.chaining.sites, self.chaining.jumps) {
            return Ok(());
        }
        self.chaining.sites = on;
        self.chaining.jumps = on;
        self.chaining.links.forget();
        self.leave_shared()?;
        if self.jit.is_some() {
            let mut jit = jit::Jit::with_capacity(self.code_bytes)?;
            jit.spread_jump_spaces();
            jit.set_perf_map(self.jit_perf_map)?;
            self.jit = Some(jit);
        }
        Ok(())
    }

    pub fn chaining_enabled(&self) -> bool {
        self.chaining.sites || self.chaining.jumps
    }

    /// The bytes of the code region of the JIT, for the tests.
    pub fn jit_code_bytes(&self) -> Option<usize> {
        self.jit.as_ref().map(jit::Jit::capacity)
    }

    /// The jumps of compiled code that are linked now, for the tests.
    pub fn jit_links(&self) -> usize {
        self.jit.as_ref().map_or(0, jit::Jit::linked)
    }

    /// Set every linked jump back to its stub and empty the jump cache and the
    /// CPU's own table beside it: every block is dropped, or the code under
    /// them may have changed.
    fn unlink_all(&mut self) {
        self.chaining.links.forget();
        if let Some(jit) = &mut self.jit {
            jit.unlink_all();
        }
        self.forget_near();
    }

    /// Unlink the blocks that the caches dropped (3e DESIGN.md H5), and free
    /// them. A turn of a store empties the jump cache, and leaves the links
    /// to be cut a few at a time (card #2967): compiled code that goes from
    /// block to block makes no lookup, so a block that still runs comes back
    /// from the old generation only when no link leads to it.
    fn unlink_dropped(&mut self) {
        let links = &mut self.chaining.links;
        for cache in [&mut self.blocks, &mut self.singles] {
            let Some(jit) = &mut self.jit else {
                cache.turned = false;
                for block in cache.left.drain(..).chain(cache.replaced.drain(..)) {
                    Cache::unlist(&mut cache.pages, &block);
                }
                continue;
            };
            if std::mem::take(&mut cache.turned) {
                self.jit_counts.unlinks_dropped += 1;
                links.forget();
                jit.retire_links();
            }
            // A block of the retired generation was put into the jump cache
            // before the turn at the latest, which emptied it.
            for block in cache.left.drain(..) {
                Cache::unlist(&mut cache.pages, &block);
                if let Some(code) = block.code {
                    links.forget_from(&code);
                    if jit.current(&code) {
                        jit.drop_links(code.address);
                    }
                }
            }
            for block in cache.replaced.drain(..) {
                Cache::unlist(&mut cache.pages, &block);
                self.jit_counts.unlinks_dropped += 1;
                if let Some(code) = block.code {
                    links.forget_from(&code);
                    if jit.current(&code) {
                        jit.unlink_to(code.address);
                    }
                }
            }
        }
        if let Some(jit) = &mut self.jit {
            jit.unlink_some(UNLINKS);
        }
    }

    /// Turn K3 on or off (3e DESIGN.md K3). On: the JIT is on, and every
    /// block that it compiled runs in the interpreter first and then as
    /// compiled code from the same state, with the accesses of the
    /// interpreter served to it. A difference stops the CPU with
    /// `Stop::Host` and a report that begins with `K3:`. Blocks compiled
    /// before are compiled again, so that each knows what K3 needs.
    pub fn set_jit_check(&mut self, on: bool) -> std::io::Result<()> {
        if on {
            if self.jit.is_none() {
                self.set_jit(true)?;
            }
            // Compiled code chains to the blocks that go now. Blocks that
            // the CPU shares know what K3 needs (`shared::Checked`).
            self.unlink_all();
            self.blocks = Cache::new();
            self.singles = Cache::new();
        }
        self.jit_check = on;
        Ok(())
    }

    /// Whether K3 checks the blocks.
    pub fn jit_check_enabled(&self) -> bool {
        self.jit_check
    }

    /// K3 checks the first `runs` runs of each compiled block, and every
    /// later run of it is a plain run of its code. Every block that runs is
    /// still checked, the first time and as many more as `runs` allows:
    /// what a boot asks for when a check of every run is too slow for its
    /// timeouts. `u32::MAX`, the default, checks every run.
    pub fn set_jit_check_runs(&mut self, runs: u32) {
        self.jit_check_runs = runs.max(1);
    }

    /// The runs of each compiled block that K3 checks when it is on.
    pub fn jit_check_runs(&self) -> u32 {
        self.jit_check_runs
    }

    /// Put a defect into every block that the JIT compiles from now on, to
    /// show that K2 and K3 catch it (3e DESIGN.md J2). For tests only.
    pub fn seed_jit_defect(&mut self, defect: JitDefect) {
        if let Some(jit) = &mut self.jit {
            jit.seed_defect(defect);
        }
    }

    /// Whether the jumps of the blocks compiled from now on that can be linked
    /// are inside eight aligned bytes (card #3130), whatever
    /// `VMLAB_HV_JIT_ALIGN` says. For tests.
    pub fn set_jit_align(&mut self, on: bool) {
        if let Some(jit) = &mut self.jit {
            jit.align_jumps = on;
        }
    }

    /// Whether the blocks compiled from now on count their inline accesses,
    /// their jumps to the next block and their hits of the jump cache (card
    /// #3133), whatever `VMLAB_HV_JIT_COUNTS` says. For tests.
    pub fn set_jit_counting(&mut self, on: bool) {
        if let Some(jit) = &mut self.jit {
            jit.counting = on;
        }
    }

    /// What the JIT did since the CPU was made.
    pub fn jit_counts(&self) -> JitCounts {
        let mut counts = self.jit_counts;
        if let Some(jit) = &self.jit {
            counts.compiled = jit.stats.compiled;
            counts.refused = jit.stats.refused;
            counts.bytes = jit.stats.bytes;
            counts.resets = jit.stats.resets;
            counts.compile_ns = jit.stats.compile_ns;
            counts.memory_resets = jit.stats.memory_resets;
            counts.fused = jit.stats.fused;
            counts.lazy = jit.stats.lazy;
            counts.linkable = jit.stats.linkable;
            counts.crossing = jit.stats.crossing;
            counts.padding = jit.stats.padding;
            counts.guest = jit.stats.guest;
            counts.hot = jit.stats.hot;
            counts.counting = jit.counting;
            counts.links = jit.stats.links;
            counts.unlinks = jit.stats.unlinks;
            counts.fills = jit.stats.fills;
            counts.clears = jit.stats.clears;
            counts.jump_drops = jit.jump_drops();
        }
        counts.jump_spaces = self.side.mmu.spaces();
        if let Some(fast) = self.side.mmu.fast() {
            counts.tlb_fills = fast.fills;
            counts.tlb_flushes = fast.flushes;
            counts.tlb_scans = fast.scans;
            counts.tlb_flush_ns = fast.flush_ns;
        }
        counts.machine = self.side.machine;
        counts.translations = self.translations;
        counts.translation_ns = self.translation_ns;
        counts.lifted_again = self.translator.again;
        counts.lift_again_ns = self.translator.again_ns;
        counts.joins = self.joins;
        counts.side_exits = self.side_exits;
        (counts.pan_changes, counts.pan_drops) = self.side.mmu.pan_counts();
        counts.shared = self.shared_counts();
        counts
    }

    /// The physical address of the virtual address `va`, when it has one,
    /// whatever its permissions. Nothing is changed.
    pub fn physical_address(&mut self, va: u64) -> Option<u64> {
        self.walk_trace(va).1
    }

    /// Walk the translation tables for `va` without the TLB: the
    /// descriptors that the walk reads, as physical address and value, and
    /// the physical address when `va` has one. Nothing is changed.
    pub fn walk_trace(&mut self, va: u64) -> (Vec<(u64, u64)>, Option<u64>) {
        self.side.mmu.sync(&self.state);
        self.side.mmu.trace(&mut self.memory, va)
    }

    /// Whether the last exception was an alignment fault of an access that
    /// left its 4K page from Device memory of stage 2 alone, which the
    /// lockstep `el2-s2` does not follow (card Z20 of phase asahi). The
    /// mark clears.
    pub fn take_crossed_stage2_device(&mut self) -> bool {
        std::mem::take(&mut self.side.crossed_stage2_device)
    }

    /// The ASID that the TLB of the CPU looks entries up with now, and its
    /// entry for the page of `va` under that ASID, as the TLB holds it
    /// (the trace of the lockstep, card #1570). Nothing is changed.
    pub fn tlb_entry(&self, va: u64) -> (u16, Option<vmlab_hv_tcg::tlb::Entry>) {
        (self.side.mmu.asid(), self.side.mmu.entry(va))
    }

    /// The count of translations that the TLB of the CPU holds.
    pub fn tlb_entries(&self) -> usize {
        self.side.mmu.entries()
    }

    /// The fast TLB of compiled code (3e DESIGN.md H7), while the JIT is on.
    pub fn fast_tlb(&self) -> Option<&jit::tlb::FastTlb> {
        self.side.mmu.fast()
    }

    /// Keep the loads and stores of the CPU from now on, or stop keeping
    /// them. `take_accesses` empties the list.
    pub fn log_accesses(&mut self, on: bool) {
        self.side.log = on.then(Vec::new);
    }

    /// The loads and stores since the last call, in their order.
    pub fn take_accesses(&mut self) -> Vec<Access> {
        self.side
            .log
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }

    /// Turn the guest trace on with `trace`, or off with `None` (card
    /// MC6b, `crate::trace`). On: the CPU keeps its accesses, and runs one
    /// block per dispatch, under the JIT without chaining and superblocks,
    /// so that every block start is seen. The blocks translated before are
    /// dropped. Off: the switches are as they were, and the log of
    /// accesses is off.
    pub fn set_trace(&mut self, trace: Option<crate::trace::Trace>) -> std::io::Result<()> {
        match trace {
            Some(trace) => {
                if self.traced.is_none() {
                    self.traced = Some([
                        self.chaining.sites,
                        self.chaining.jumps,
                        self.chaining.serve,
                        self.chaining.terminal,
                        self.superblocks,
                    ]);
                }
                self.chaining.serve = false;
                self.chaining.terminal = false;
                self.superblocks = false;
                self.set_chaining(false)?;
                self.side.log = Some(Vec::new());
                self.trace = Some(Box::new(trace));
            }
            None => {
                self.trace = None;
                self.side.log = None;
                if let Some([sites, jumps, serve, terminal, superblocks]) = self.traced.take() {
                    self.set_chaining(sites || jumps)?;
                    self.chaining.sites = sites;
                    self.chaining.jumps = jumps;
                    self.chaining.serve = serve;
                    self.chaining.terminal = terminal;
                    self.superblocks = superblocks;
                }
            }
        }
        let state = self.state.clone();
        let (irq, fiq) = (self.irq, self.fiq);
        self.replace_state(state);
        (self.irq, self.fiq) = (irq, fiq);
        Ok(())
    }

    /// Count the `MRS`, `MSR` and `DC ZVA` that end their block, by register,
    /// from now on, or stop and forget them.
    pub fn count_registers(&mut self, on: bool) {
        self.side.asked = on.then(Default::default);
    }

    /// The counts of `count_registers`, while they are on.
    pub fn asked(&self) -> Option<&Asked> {
        self.side.asked.as_deref()
    }

    /// The guest trace, while it is on.
    pub fn trace(&self) -> Option<&crate::trace::Trace> {
        self.trace.as_deref()
    }

    /// The lines that the guest trace wrote since the last call, for the
    /// log of the run.
    pub fn take_trace_reports(&mut self) -> Vec<String> {
        self.trace
            .as_mut()
            .map(|trace| trace.take_reports())
            .unwrap_or_default()
    }

    /// Take the event of `WFE` when one is pending, and clear the event
    /// register (card #1607): `SEV` or `SEVL` of this CPU, `SEV` of
    /// another, the exclusive mark of this CPU gone, which the store of
    /// another CPU does, and the event stream of the generic timer since
    /// the register was last cleared. The machine asks this while a CPU
    /// waits after `Stop::WaitEvent`.
    pub fn take_event(&mut self) -> bool {
        let now = self.clock.count();
        let mut event = std::mem::take(&mut self.side.event);
        if let Some((shootdown, id)) = &self.shootdown {
            event |= shootdown.take_event(*id);
        }
        event |= self.mark_gone();
        event |= self.stream_sent(now);
        if event {
            self.side.stream_seen = now;
        }
        event
    }

    /// Whether the exclusive mark of the CPU is gone since its load: a
    /// stamped write moved the generation of its granules, or the memory
    /// no longer holds the value of the load. The mark ends then, as the
    /// global monitor of the architecture clears and sends the CPU its
    /// event, so that the next `WFE` waits again.
    fn mark_gone(&mut self) -> bool {
        let Some(mark) = self.side.exclusive else {
            return false;
        };
        let len = usize::from(mark.bytes);
        let mut now = [0u8; 16];
        // Only RAM is read again: a read of a device can change it.
        let ram = self
            .memory
            .ram_bounds(mark.phys)
            .is_some_and(|(_, last)| mark.phys + len as u64 - 1 <= last);
        let gone = self.memory.reservation_generation(mark.phys, len) != mark.generation
            || ram && self.memory.read(mark.phys, &mut now[..len]).is_err()
            || ram && {
                let held = u128::from(self.side.exclusive_value)
                    | u128::from(self.side.exclusive_high) << 64;
                u128::from_le_bytes(now) != held & bits_mask(mark.bytes)
            };
        if gone {
            self.side.exclusive = None;
        }
        gone
    }

    /// The event stream: the timer sent an event after `stream_seen` up to
    /// `now`. The stream of EL1 watches the virtual counter, that of EL2
    /// the physical one.
    fn stream_sent(&self, now: u64) -> bool {
        let seen = self.side.stream_seen;
        let regs = &self.state.system.regs;
        let offset = self.state.virtual_offset();
        timer::stream_sent(
            regs[reg::CNTKCTL_EL1],
            seen.wrapping_sub(offset),
            now.wrapping_sub(offset),
        ) || (self.state.has_el2() && timer::stream_sent(regs[reg::CNTHCTL_EL2], seen, now))
    }

    /// The count of the system counter at which the event stream sends the
    /// next event, when it is on (card #1607).
    pub fn event_stream_deadline(&self) -> Option<u64> {
        let now = self.clock.count();
        let regs = &self.state.system.regs;
        let offset = self.state.virtual_offset();
        let el1 = timer::stream_next(regs[reg::CNTKCTL_EL1], now.wrapping_sub(offset))
            .map(|next| next.wrapping_add(offset));
        let el2 = if self.state.has_el2() {
            timer::stream_next(regs[reg::CNTHCTL_EL2], now)
        } else {
            None
        };
        el1.into_iter().chain(el2).min()
    }

    /// Whether the CPU holds an exclusive mark, which a store of another
    /// CPU can end while it waits in `WFE`.
    pub fn holds_mark(&self) -> bool {
        self.side.exclusive.is_some()
    }

    /// The CPU starts (`on`) or ends a wait in `WFE` with an exclusive
    /// mark: an exclusive store or an atomic of another CPU then wakes the
    /// machine's wait through the mailbox (`Shootdown::set_wake`).
    pub fn watch_mark(&self, on: bool) {
        if let Some((shootdown, id)) = &self.shootdown {
            shootdown.watch(*id, on);
        }
    }

    /// End the exclusive reservation of the CPU, as `CLREX` and an exception
    /// return do.
    pub fn clear_exclusive(&mut self) {
        self.side.exclusive = None;
    }

    #[cfg(test)]
    pub(crate) fn mmu(&mut self) -> &mut Mmu {
        &mut self.side.mmu
    }

    /// Put the CPU into `state` from outside the guest: a reset, a snapshot
    /// restore or a write of the debug port. What the CPU derived from the
    /// state and the memory before is dropped: the TLB
    /// (its entries are tagged and survive a new table base, and a restore
    /// can bring other tables under the same base), the translated blocks,
    /// the code pages and the exclusive reservation. The next `run` builds
    /// them again. The interrupt inputs, the counters, the counts of
    /// `count_registers` and the log of accesses stay.
    pub fn replace_state(&mut self, state: State) {
        // The blocks that the CPUs share go too when none of them runs: the
        // machine is paused (macos-m1 card #3145, I9).
        if let Some(member) = &self.shared {
            member.empty_idle();
        }
        self.start(state);
    }

    /// `replace_state` for PSCI `CPU_ON` in a machine that runs: the blocks
    /// that the CPU shares with the others stay. Each is of the code that
    /// the memory holds, or no lookup finds it.
    pub fn start(&mut self, state: State) {
        self.state = state;
        let log = self.side.log.take();
        let asked = self.side.asked.take();
        let by_page = self.side.by_page;
        self.side = Side::new(&self.state);
        self.side.by_page = by_page;
        self.side.log = log;
        self.side.asked = asked;
        // The event register is not in the state: a new state finds it
        // set, so that a `WFE` it waits in wakes once rather than an
        // event is lost (card #1607).
        self.side.event = true;
        self.side.mmu.set_fast(self.jit.is_some());
        // Compiled code chains to the blocks that go now (3e DESIGN.md K7).
        self.unlink_all();
        self.translator.forget();
        self.chaining.seen = self.side.mmu.jump_changes();
        if let Some(jit) = &mut self.jit {
            jit.clear_jumps();
        }
        self.blocks = Cache::new();
        self.singles = Cache::new();
        self.generation = self.memory.generation();
        self.own_generation = self.memory.own_generation().unwrap_or(0);
        self.code_ends = self.memory.code_ends().unwrap_or(0);
        self.code_memory = self.memory.host_mapping();
        self.epoch += 1;
        self.taken = None;
    }

    /// What the system registers read that is not in the state.
    pub fn environment(&self) -> Environment {
        Environment {
            count: self.clock.count(),
            irq: self.irq,
            fiq: self.fiq,
        }
    }

    /// The output lines of the generic timer now.
    pub fn timer_lines(&self) -> timer::Lines {
        timer::lines(
            &self.state.system.timers,
            self.clock.count(),
            self.state.virtual_offset(),
        )
    }

    /// The count of the system counter at which a timer line rises next.
    pub fn timer_deadline(&self) -> Option<u64> {
        timer::deadline(
            &self.state.system.timers,
            self.clock.count(),
            self.state.virtual_offset(),
        )
    }

    fn take(&mut self, cause: Cause, pc: u64) {
        // An exception is a point where the CPU sees new code.
        self.settle();
        // A fault of stage 2 at a load or a store says which register the
        // access moves, where one instruction of the plain kinds made it
        // (E9 of phase asahi): a hypervisor emulates the access from it.
        // QEMU's `max` says it for an alignment fault of stage 2 too (the
        // lockstep `el2-s2` of card Z20).
        let cause = match cause {
            Cause::Exception(Exception::Stage2Abort {
                status,
                instruction: false,
                write,
                cache: false,
                s1ptw: false,
                address,
                ipa,
                access: 0,
            }) => Cause::Exception(Exception::Stage2Abort {
                status,
                instruction: false,
                write,
                cache: false,
                s1ptw: false,
                address,
                ipa,
                access: self.word_at(pc).map_or(0, access_syndrome),
            }),
            other => other,
        };
        let from = self.state.context.el;
        exception::enter(&mut self.state, cause, pc);
        if let Some(trace) = &mut self.trace
            && let Cause::Exception(exception) = cause
        {
            let to = self.state.context.el;
            trace.taken(
                exception.syndrome_to(from, to),
                exception.far(pc),
                pc,
                (from, to),
                &self.state,
                self.side.log.as_mut(),
            );
        }
        self.side.mmu.set_pan(self.state.pan);
        // An entry can change the regime (E6 of phase asahi).
        if self.state.has_el2() {
            self.side.mmu.sync(&self.state);
        }
        self.exceptions += 1;
        self.taken = Some(Taken {
            cause,
            from: pc,
            to: self.state.pc(),
        });
    }

    fn raise(&mut self, exception: Exception, pc: u64) {
        self.take(Cause::Exception(exception), pc);
    }

    /// The instruction at `pc`, which ran at the level of the state: `None`
    /// where its page has no translation now.
    fn word_at(&mut self, pc: u64) -> Option<u32> {
        let user = self.state.context.el == 0;
        let (phys, _) = self
            .side
            .mmu
            .translate(&mut self.memory, pc, Kind::Execute, user)
            .ok()?;
        let mut bytes = [0u8; 4];
        self.memory.read(phys, &mut bytes).ok()?;
        Some(u32::from_le_bytes(bytes))
    }

    fn note(&mut self, unknown: Unknown) {
        if self.unknown.len() < UNKNOWN_ENTRIES {
            self.unknown.insert(unknown);
        }
    }

    /// The machine does not serve the hypercall that stopped the loop at
    /// `pc`: the guest takes the Undefined Instruction exception there, as
    /// on a CPU without EL2 and EL3.
    /// Where the call was the first instruction after an indirect branch,
    /// the exception saves the BTYPE that it was checked against (N16).
    pub fn refuse_hypercall(&mut self, pc: u64) {
        self.raise(Exception::Undefined, pc);
    }

    /// `MRS` or `MSR` at `pc`. `Err`: the exception that it takes.
    fn register(&mut self, encoding: u16, rt: u8, write: bool) -> Result<(), Exception> {
        // SPRR and GXF (phase asahi N21, N22, card Z18), on a model with
        // them: the core answers, before the machine's hook.
        if let Some(done) = guarded_register(&mut self.state, &mut self.side, encoding, rt, write) {
            return done;
        }
        let value = match rt {
            31 => 0,
            n => self.state.x(usize::from(n)),
        };
        let Some(row) = sysreg::find(encoding) else {
            // The bits of EL2 trap an encoding without a row too: TIDCP the
            // registers of the implementation, which the machine's hook
            // serves, and TID3 the ID space (E9 of phase asahi).
            if self.state.context.guest && sysreg::hyp_traps(encoding, write, &self.state) {
                let iss = sysreg::trap_iss(encoding, rt.into(), write);
                return Err(Exception::SystemTrapEl2(iss));
            }
            if let Some(hook) = &self.hooks.register
                && let Some(read) = hook(&mut self.state, encoding, write.then_some(value))
            {
                if !write && rt != 31 {
                    self.state.set_x(usize::from(rt), read);
                }
                return Ok(());
            }
            // IDS (N12): an `MRS` of an encoding of the ID space that has
            // no register traps, at EL1 too, as on QEMU's `max`.
            if !write
                && sysreg::id_space(encoding)
                && self
                    .state
                    .system
                    .model
                    .extensions
                    .contains(sysreg::Extensions::IDS)
            {
                let iss = sysreg::trap_iss(encoding, rt.into(), write);
                return Err(Exception::SystemTrap(iss));
            }
            self.note(Unknown::Register { encoding, write });
            return Err(Exception::Undefined);
        };
        match sysreg::check(row, write, &self.state) {
            Ok(()) => {}
            Err(Denied::Undefined) => {
                // A row of an extension that the model does not have leaves
                // the encoding to the machine's hook, as one without a row:
                // a machine with a GICv3 serves ICC_SRE_EL1 itself, which
                // the GICv3 virtual CPU interface of `apple-m1` has as a
                // row (E9 of phase asahi).
                if !self
                    .state
                    .system
                    .model
                    .extensions
                    .contains(sysreg::ROWS[row].needs)
                    && let Some(hook) = &self.hooks.register
                    && let Some(read) = hook(&mut self.state, encoding, write.then_some(value))
                {
                    if !write && rt != 31 {
                        self.state.set_x(usize::from(rt), read);
                    }
                    return Ok(());
                }
                if matches!(sysreg::ROWS[row].kind, sysreg::Kind::Absent(_)) {
                    self.note(Unknown::Register { encoding, write });
                }
                return Err(Exception::Undefined);
            }
            Err(Denied::Trapped) => {
                let iss = sysreg::trap_iss(encoding, rt.into(), write);
                return Err(Exception::SystemTrap(iss));
            }
            Err(Denied::TrappedEl2) => {
                let iss = sysreg::trap_iss(encoding, rt.into(), write);
                return Err(Exception::SystemTrapEl2(iss));
            }
            Err(Denied::Fp) => return Err(Exception::FpAccess),
        }
        // The register that the name reaches at this level (E4 of phase
        // asahi).
        let row = sysreg::redirect(row, &self.state);
        if write && timer_row(row) {
            self.timer_written = true;
        }
        access_register(
            &mut self.state,
            &mut self.side,
            (&self.clock, self.irq, self.fiq),
            row,
            rt,
            write,
        );
        Ok(())
    }

    /// The flushes of the whole TLB since the CPU was made (card MC6, MR5).
    pub fn tlb_flushes(&self) -> u64 {
        self.side.mmu.flushes()
    }

    /// An Apple instruction of GXF at `pc` (phase asahi N22, card Z18):
    /// `genter`, `gexit` and `at_as1elx`. `false`: `word` is none of them,
    /// or it is undefined here, and nothing ran.
    fn gxf(&mut self, word: u32, pc: u64) -> Result<bool, Stop> {
        use crate::gxf::{AT_AS1ELX, GENTER, GEXIT};
        let ran = match word {
            GEXIT => {
                let ran = crate::gxf::gexit(&mut self.state);
                self.gxf_exits += u64::from(ran);
                ran
            }
            _ if word & !0x1f == GENTER => {
                let ran = crate::gxf::genter(&mut self.state, pc, word & 0x1f);
                self.gxf_entries += u64::from(ran);
                ran
            }
            _ if word & !0x1f == AT_AS1ELX && self.state.context.el != 0 => {
                let rt = (word & 0x1f) as usize;
                let address = if rt == 31 { 0 } else { self.state.x(rt) };
                let controls = *self.side.mmu.controls();
                let par = match Mmu::walk_with(&controls, &mut self.memory, address, false) {
                    Ok(page) => mmu::par_of(&page),
                    Err(Miss::Fault(fault)) => mmu::par_fault(fault),
                    Err(Miss::Host(message)) => return Err(Stop::Host(message)),
                };
                if rt != 31 {
                    self.state.set_x(rt, par);
                }
                self.state.set_pc(pc.wrapping_add(4));
                return Ok(true);
            }
            _ => false,
        };
        if ran {
            let flushes = self.side.mmu.flushes();
            self.side.mmu.set_pan(self.state.pan);
            self.side.mmu.sync(&self.state);
            self.gxf_flushes += self.side.mmu.flushes() - flushes;
            self.clear_exclusive();
            // A change of the level is a point where the CPU sees new code.
            self.settle();
        }
        Ok(ran)
    }

    /// An instruction of AMX (card #2974, `crate::amx`). The inner `Err`: the
    /// exception that it takes, and then nothing of it happened.
    fn amx(&mut self, word: u32) -> Result<Result<(), Exception>, Stop> {
        use crate::amx::{self, Form, Transfer};
        let form = amx::form(word);
        if form == Form::Undefined {
            self.note(Unknown::Matrix {
                operation: (word >> 5 & 31) as u8,
                operand: (word & 31) as u8,
            });
            return Ok(Err(Exception::Undefined));
        }
        if let Err(exception) = amx::check(&self.state, form) {
            return Ok(Err(exception));
        }
        let operand = |register: u8| match register {
            31 => 0,
            n => self.state.x(n.into()),
        };
        match form {
            Form::Data(operation, register) => {
                let operand = operand(register);
                if let Some(file) = &mut self.state.amx.file {
                    amx::data(file, operation, operand);
                }
            }
            Form::Memory(operation, register) => {
                let transfer = Transfer::of(operation, operand(register));
                return self.amx_transfer(transfer);
            }
            Form::Set | Form::Clr | Form::Undefined => {
                amx::toggle(&mut self.state, form == Form::Set);
            }
        }
        Ok(Ok(()))
    }

    /// A load or a store of AMX. A load changes the registers once every
    /// byte is read. A store writes once every page is found to take it.
    fn amx_transfer(
        &mut self,
        transfer: crate::amx::Transfer,
    ) -> Result<Result<(), Exception>, Stop> {
        let user = self.state.context.el == 0;
        let (va, write) = (transfer.address, transfer.write);
        let failed = |fault: Fault| match fault {
            Fault::Abort(fault, at) => Ok(Err(Exception::of_data_fault(fault, write, false, at))),
            Fault::Host(message) => Err(Stop::Host(message)),
        };
        // A pair is aligned to its 128 bytes, a single needs no alignment.
        if transfer.bytes == 128 && va % 128 != 0 {
            return Ok(Err(Exception::of_data_fault(
                mmu::Fault::ALIGNMENT,
                write,
                false,
                va,
            )));
        }
        let Some(mut file) = self.state.amx.file.take() else {
            return Ok(Ok(()));
        };
        let mut bytes = [0; 128];
        let parts = (0..transfer.bytes).step_by(8);
        let mut done = Ok(Ok(()));
        if write {
            transfer.store(&mut file, &mut bytes);
            let last = va.wrapping_add(transfer.bytes as u64 - 1);
            let pages = [va, last & !0xfff];
            let pages = &pages[..1 + usize::from(last & !0xfff > va)];
            for at in pages {
                if let Err(fault) = self
                    .side
                    .resolve(&mut self.memory, *at, 1, Kind::Write, user)
                {
                    done = failed(fault);
                    break;
                }
            }
        }
        for part in parts {
            if !matches!(done, Ok(Ok(()))) {
                break;
            }
            let at = va.wrapping_add(part as u64);
            let lane = &mut bytes[part..part + 8];
            if write {
                let mut value = [0; 16];
                value[..8].copy_from_slice(lane);
                let value = u128::from_le_bytes(value);
                match self.side.store(&mut self.memory, at, 8, value, user, true) {
                    Ok(()) | Err(Unstored::Retry) => {}
                    Err(Unstored::Fault(fault) | Unstored::ReadFault(fault)) => {
                        done = failed(fault);
                    }
                }
            } else {
                match self.side.load(&mut self.memory, at, 8, false, user) {
                    Ok(value) => lane.copy_from_slice(&value.to_le_bytes()[..8]),
                    Err(fault) => done = failed(fault),
                }
            }
        }
        if !write && matches!(done, Ok(Ok(()))) {
            transfer.load(&mut file, &bytes);
        }
        self.state.amx.file = Some(file);
        if self.side.code_written {
            self.settle();
        }
        done
    }

    /// `wkdmc` or `wkdmd` (card #3485, `crate::wkdm`). The inner `Err`: the
    /// exception that it takes. The whole source is read before a byte is
    /// written, and nothing is written before every page of the destination
    /// is found to take it: a call that faults can run again.
    fn page_compression(&mut self, form: crate::wkdm::Form) -> Result<Result<(), Exception>, Stop> {
        use crate::wkdm::{self, Expanded, Expander, Form, PAGE};
        let register = |n: u8| match n {
            31 => 0,
            n => self.state.x(n.into()),
        };
        let page_of = |va: u64| va & !(PAGE as u64 - 1);
        let data_of = |va: u64| va & !(wkdm::ALIGN - 1);
        let mut source = [0; PAGE];
        let mut out = [0; PAGE];
        let (status, from, done) = match form {
            Form::Compress { from, to } => {
                let (page, data) = (page_of(register(from)), data_of(register(to)));
                let mut done = self.copy_in(page, &mut source);
                let mut status = 0;
                if done.is_ok() {
                    let packed = wkdm::compress(&source, &mut out);
                    status = packed.status;
                    done = self.copy_out(data, &out[..packed.bytes]);
                }
                (status, from, done)
            }
            Form::Expand { from, to } => {
                let (data, page) = (data_of(register(from)), page_of(register(to)));
                // The data says where it ends, so it is read to the end of a
                // page of 4 KiB, and then page by page while it goes on.
                let (mut have, mut end) = (0, 0x1000 - (data & 0xfff) as usize);
                let mut expander = Expander::default();
                loop {
                    let part = &mut source[have..end];
                    if let Err(fault) = self.copy_in(data.wrapping_add(have as u64), part) {
                        break (0, from, Err(fault));
                    }
                    if let Expanded::Done(status) = expander.go_on(&source[..end], &mut out) {
                        break (status, from, self.copy_out(page, &out));
                    }
                    (have, end) = (end, PAGE.min(end + 0x1000));
                }
            }
        };
        if self.side.code_written {
            self.settle();
        }
        match done {
            Err((Fault::Abort(fault, at), write)) => {
                return Ok(Err(Exception::of_data_fault(fault, write, false, at)));
            }
            Err((Fault::Host(message), _)) => return Err(Stop::Host(message)),
            Ok(()) => {}
        }
        match form {
            Form::Compress { .. } => self.pages_compressed += 1,
            Form::Expand { .. } => self.pages_expanded += 1,
        }
        self.pages_refused += u64::from(matches!(status, wkdm::FULL | wkdm::WRONG));
        if from != 31 {
            self.state.set_x(from.into(), status);
        }
        Ok(Ok(()))
    }

    /// The parts of the `count` bytes at `va` that are each in one page of
    /// the TLB: the offset, the address and the size of each.
    fn parts(va: u64, count: usize) -> impl Iterator<Item = (usize, u64, usize)> {
        let mut offset = 0;
        std::iter::from_fn(move || {
            let at = va.wrapping_add(offset as u64);
            let size = (0x1000 - (at & 0xfff) as usize).min(count - offset);
            let part = (offset, at, size);
            offset += size;
            (size != 0).then_some(part)
        })
    }

    /// Read `bytes` at `va` at the level of the state, part by part.
    fn copy_in(&mut self, va: u64, bytes: &mut [u8]) -> Result<(), (Fault, bool)> {
        let user = self.state.context.el == 0;
        for (offset, at, size) in Self::parts(va, bytes.len()) {
            let part = &mut bytes[offset..offset + size];
            self.side
                .resolve(&mut self.memory, at, 1, Kind::Read, user)
                .and_then(|spot| {
                    self.side
                        .read_phys(&mut self.memory, spot.first, part)
                        .map_err(|error| Fault::memory(error, at))
                })
                .map_err(|fault| (fault, false))?;
        }
        Ok(())
    }

    /// Write `bytes` at `va` at the level of the state, once every page
    /// takes them. A page of translated code is one no more.
    fn copy_out(&mut self, va: u64, bytes: &[u8]) -> Result<(), (Fault, bool)> {
        let user = self.state.context.el == 0;
        for (_, at, _) in Self::parts(va, bytes.len()) {
            self.side
                .resolve(&mut self.memory, at, 1, Kind::Write, user)
                .map_err(|fault| (fault, true))?;
        }
        for (offset, at, size) in Self::parts(va, bytes.len()) {
            self.side
                .fill(&mut self.memory, at, &bytes[offset..offset + size], user)
                .map_err(|fault| (fault, true))?;
        }
        Ok(())
    }

    /// `MSR` of a PSTATE field with an immediate.
    fn pstate(&mut self, field: PstateField, immediate: u8) -> Result<(), Exception> {
        let done = pstate(&mut self.state, field, immediate);
        self.side.mmu.set_pan(self.state.pan);
        done
    }

    /// `SYS` (or `SYSL` when `read`) of the operation op1:CRn:CRm:op2 with
    /// the register `rt`: a cache, TLB or address translation operation.
    /// The inner `Err`: the exception that it takes.
    fn operation(
        &mut self,
        encoding: u16,
        rt: u8,
        read: bool,
    ) -> Result<Result<(), Exception>, Stop> {
        match operation(
            &mut self.state,
            &mut self.side,
            &mut self.memory,
            encoding,
            rt,
            read,
        )? {
            Some(done) => Ok(done),
            None => self.unknown_operation(encoding, read),
        }
    }

    #[inline(always)]
    fn read_lines(&mut self) {
        if let Some(lines) = &self.lines {
            use std::sync::atomic::Ordering;
            self.irq = lines.irq.load(Ordering::Acquire);
            self.fiq = lines.fiq.load(Ordering::Acquire);
            if lines.serror.load(Ordering::Relaxed) && lines.serror.swap(false, Ordering::AcqRel) {
                self.state.serror = true;
            }
        }
    }

    /// Apply what the other CPUs posted.
    fn take_mail(&mut self) {
        self.side.take_mail();
    }

    fn unknown_operation(
        &mut self,
        encoding: u16,
        read: bool,
    ) -> Result<Result<(), Exception>, Stop> {
        self.note(Unknown::Operation { encoding, read });
        Ok(Err(Exception::Undefined))
    }

    /// Run the last instruction of a block, at `pc`.
    fn trap(&mut self, pc: u64, trap: Trap) -> Result<(), Stop> {
        let el0 = self.state.context.el == 0;
        let next = pc.wrapping_add(4);
        // The SCTLR of the regime that EL0 runs in (E4 of phase asahi).
        let sctlr = self.state.sctlr();
        if self.side.asked.is_some() {
            let what = What::of(&trap, &self.state);
            self.side.count(what, self.state.context.el, true);
        }
        let done = match trap {
            Trap::Exception(exception) => Err(exception),
            Trap::Unknown(word) if crate::gxf::present(&self.state) && self.gxf(word, pc)? => {
                return Ok(());
            }
            Trap::Unknown(word) if crate::amx::is(word) && crate::amx::present(&self.state) => {
                self.amx(word)?
            }
            Trap::Unknown(word)
                if self.state.context.el == 2
                    && self
                        .state
                        .system
                        .model
                        .extensions
                        .contains(sysreg::Extensions::WKDM)
                    && let Some(form) = crate::wkdm::form(word) =>
            {
                self.page_compression(form)?
            }
            Trap::Unknown(word) => {
                if let Some(hook) = self.hooks.instruction
                    && hook(&mut self.state, word)
                {
                    Ok(())
                } else {
                    self.note(Unknown::Encoding(word));
                    Err(Exception::Undefined)
                }
            }
            // A call from EL0 to what is above EL1 does not exist.
            Trap::Hvc(_) | Trap::Smc(_) if el0 => Err(Exception::Undefined),
            // On a model with EL2, `HVC` is an exception to EL2 unless
            // HCR_EL2.HCD makes it undefined (E5 of phase asahi).
            Trap::Hvc(_)
                if self.state.has_el2()
                    && self.state.system.regs[reg::HCR_EL2] & sysreg::HCR_HCD != 0 =>
            {
                Err(Exception::Undefined)
            }
            Trap::Hvc(immediate) if self.state.has_el2() => {
                Err(Exception::HypervisorCall(immediate))
            }
            // HCR_EL2.TSC traps `SMC` of a guest at EL1 to EL2, before the
            // machine sees the call (E9 of phase asahi).
            Trap::Smc(immediate)
                if self.state.context.guest
                    && self.state.system.regs[reg::HCR_EL2] & sysreg::HCR_TSC != 0 =>
            {
                Err(Exception::SmcTrap(immediate))
            }
            Trap::Hvc(immediate) | Trap::Smc(immediate) => {
                self.state.set_pc(next);
                return Err(Stop::Hypercall {
                    conduit: if matches!(trap, Trap::Hvc(_)) {
                        Conduit::Hvc
                    } else {
                        Conduit::Smc
                    },
                    immediate,
                    pc,
                });
            }
            Trap::Eret | Trap::EretAuth { .. } if el0 => Err(Exception::Undefined),
            Trap::EretAuth { key_b } => {
                use crate::helpers::pauth::{self, Key, Operation};
                let key = if key_b { Key::Ib } else { Key::Ia };
                let elr = exception::return_address(&self.state);
                let sp = self.state.sp();
                let (target, checked) = pauth::run(&self.state, Operation::Combined, key, elr, sp);
                if !checked {
                    self.raise(Exception::PointerAuth(key.iss()), pc);
                    return Ok(());
                }
                exception::exception_return_to(&mut self.state, target);
                self.side.mmu.set_pan(self.state.pan);
                if self.state.has_el2() {
                    self.side.mmu.sync(&self.state);
                }
                self.side.returned();
                self.settle();
                return Ok(());
            }
            Trap::Eret => {
                exception::exception_return(&mut self.state);
                self.side.mmu.set_pan(self.state.pan);
                // A return can change the regime (E6 of phase asahi).
                if self.state.has_el2() {
                    self.side.mmu.sync(&self.state);
                }
                self.side.returned();
                // A return is a point where the CPU sees new code.
                self.settle();
                return Ok(());
            }
            Trap::ClearExclusive => {
                self.clear_exclusive();
                Ok(())
            }
            Trap::Wfi if el0 && sctlr & sctlr::NTWI == 0 => Err(Exception::WaitTrap(false)),
            Trap::Wfi if hyp_traps_wait(&self.state, false) => Err(Exception::WaitTrapEl2(false)),
            Trap::Wfi => {
                self.state.set_pc(next);
                // A line that is high wakes the CPU, masked or not, and so
                // does a virtual interrupt that EL1 takes (E9 of phase
                // asahi).
                return if self.irq || self.fiq || exception::virtual_pending(&self.state) {
                    Ok(())
                } else {
                    Err(Stop::Halt)
                };
            }
            Trap::Wfe if el0 && sctlr & sctlr::NTWE == 0 => Err(Exception::WaitTrap(true)),
            Trap::Wfe if hyp_traps_wait(&self.state, true) => Err(Exception::WaitTrapEl2(true)),
            Trap::Wfe => {
                self.state.set_pc(next);
                // An event clears the register and the CPU goes on. So
                // does a line that is high, as for `WFI`: a wake that the
                // architecture allows `WFE` at any time.
                return if self.take_event()
                    || self.irq
                    || self.fiq
                    || exception::virtual_pending(&self.state)
                {
                    Ok(())
                } else {
                    Err(Stop::WaitEvent)
                };
            }
            Trap::Sev { local } => {
                self.side.event = true;
                if !local && let Some((shootdown, id)) = &self.shootdown {
                    shootdown.send_event(*id);
                }
                Ok(())
            }
            // The machine's hook reads the PC of the access from the state
            // (the stop mode of phase macos-m1 P2, card MC4); the PC moves
            // on below once the access is done.
            Trap::Mrs { encoding, rt } => {
                self.state.set_pc(pc);
                self.register(encoding, rt, false)
            }
            Trap::Msr { encoding, rt } => {
                self.state.set_pc(pc);
                self.register(encoding, rt, true)
            }
            Trap::MsrPstate { field, immediate } => self.pstate(field, immediate),
            Trap::Sys { encoding, rt, read } => self.operation(encoding, rt, read)?,
            Trap::BranchRegister { rn, link, auth } => {
                // A branch of pointer authentication checks its target
                // first (card Y13): a failed check takes class 0x1C at the
                // branch, which sets neither PSTATE.BTYPE nor X30.
                let register = |state: &State, n: u8| match n {
                    31 => 0,
                    n => state.x(usize::from(n)),
                };
                let mut target = register(&self.state, rn);
                if let Some(auth) = auth {
                    use crate::helpers::pauth::{self, Key, Operation};
                    let key = if auth.key_b { Key::Ib } else { Key::Ia };
                    let modifier = match auth.modifier {
                        Some(31) => self.state.sp(),
                        Some(rm) => register(&self.state, rm),
                        None => 0,
                    };
                    let (checked_target, checked) =
                        pauth::run(&self.state, Operation::Combined, key, target, modifier);
                    if !checked {
                        self.raise(Exception::PointerAuth(key.iss()), pc);
                        return Ok(());
                    }
                    target = checked_target;
                }
                // The page of the branch, which ran from it: a miss here
                // is a page that a store of the block took away.
                let guarded = self
                    .side
                    .mmu
                    .page(&mut self.memory, pc, Kind::Execute)
                    .is_ok_and(|page| page.guarded);
                branch_register(&mut self.state, pc, rn, target, link, guarded);
                return Ok(());
            }
        };
        match done {
            Ok(()) => self.state.set_pc(next),
            Err(exception) => self.raise(exception, pc),
        }
        Ok(())
    }

    /// The physical address of the instruction at the PC of the state, for
    /// its execution at the level of the state.
    #[inline(always)]
    fn code_address(&mut self) -> Result<u64, Refused> {
        let pc = self.state.pc();
        let need = mmu::needed(Kind::Execute, self.state.context.el == 0);
        // An entry of the TLB is kept under the address with its tag, and
        // a PC with a tag may have another translation than a data address
        // with that tag: the slow path decides.
        if pc & 3 == 0
            && mmu::canonical(pc)
            && let Some((phys, _)) = self.side.mmu.hit(pc, 4, need)
        {
            return Ok(phys);
        }
        self.code_address_slow()
    }

    #[cold]
    fn code_address_slow(&mut self) -> Result<u64, Refused> {
        let pc = self.state.pc();
        if pc & 3 != 0 {
            return Err(Refused::Exception(Exception::PcAlignment));
        }
        let user = self.state.context.el == 0;
        match self
            .side
            .mmu
            .translate(&mut self.memory, pc, Kind::Execute, user)
        {
            Ok((phys, _)) => Ok(phys),
            Err(Miss::Fault(fault)) => {
                Err(Refused::Exception(Exception::of_fetch_fault(fault, pc)))
            }
            Err(Miss::Host(message)) => Err(Refused::Stop(Stop::Host(message))),
        }
    }

    /// Run `work`, which runs no guest code and uses no translation, with the
    /// CPU out of its run loop (macos-m1 card #3672). A translation that the
    /// CPU looked up before can be gone after it.
    fn out_of_loop<T>(&mut self, work: impl FnOnce(&mut Self) -> T) -> T {
        let was = self.side.leave_loop();
        let done = work(self);
        self.side.back_in_loop(was);
        done
    }

    /// Run `work`, which translates the block that runs next, out of the run
    /// loop. `Moved`: mail came that can end what `work` read, or the way to
    /// it. The next try then runs inside the loop, where a CPU that posts
    /// waits until the block ran: else a CPU that stores into the page all the
    /// time would keep this one from ever running it.
    fn translate_away<T>(
        &mut self,
        work: impl FnOnce(&mut Self) -> Result<T, Refused>,
    ) -> Result<T, Refused> {
        if std::mem::take(&mut self.translate_in_loop) {
            return work(self);
        }
        let was = self.side.leave_loop();
        let done = work(self);
        let before = self.side.moved;
        self.side.back_in_loop(was);
        if self.side.moved != before {
            self.translate_in_loop = true;
            if self.side.code_written {
                self.settle();
            }
            return Err(Refused::Moved);
        }
        done
    }

    /// Translate the block at the PC of the state, whose code is at the
    /// physical address `phys`: one instruction with `single`, else at most
    /// `BLOCK_INSTRUCTIONS`.
    fn translate(&mut self, phys: u64, single: bool) -> Result<BlockBox, Refused> {
        let context = self.state.context;
        // The page is watched before its stamp is taken, and the stamp is
        // taken before the code is read: a write that lands after the read
        // moves a stamp that is newer than the one of the block.
        let watched = self.memory.watch_new_code(phys);
        let watch = watched.map(|(word, _)| word);
        // H11c: no other CPU keeps a write entry of the fast TLB for the
        // page when its code is read. A page that this CPU holds code of
        // was told before. Where the CPUs share their blocks, one of them
        // tells it for all (macos-m1 card #3146, I8): the one that began the
        // watch. Another one can translate here before every CPU dropped its
        // write entry. A store through that entry looks at the watch word
        // after its bytes are written, and ends the code; one that found no
        // watch yet came before the barrier of the CPU that began it, which
        // is over when this CPU finds the page watched (`guest_bus`).
        let told = match watched {
            Some((_, new)) if self.shared.is_some() => !new,
            _ => self.side.holds_code(phys),
        };
        if self.side.shootdown.is_some() && !told {
            let before = self.side.moved;
            self.side
                .broadcast(Some(Invalidation::CodePage(phys & !0xfff)));
            // The mail of that wait, as the head of the loop takes it: what is
            // read from here on is of after it.
            if self.side.code_written {
                self.settle();
            }
            if self.side.moved != before && !matches!(self.code_address(), Ok(now) if now == phys) {
                return Err(Refused::Moved);
            }
        }
        let stamp = self.memory.code_stamp(phys, self.stamp_len(phys));
        // What the lifter reads beside the words of the code. The model of
        // a CPU that runs never changes, so its own cache needs no key for
        // the sets (phase-aarch64-v8x, E5). The shared store has one
        // (`shared::Class`).
        let source = Source {
            phys,
            context,
            features: self.state.system.model.features,
            flags: self.block_flags(single),
        };
        let memory = &mut self.memory;
        let joined = self.translator.lift(
            source,
            self.state.pc(),
            |distance| {
                let mut bytes = [0u8; 4];
                // A block stays inside one page, so one translation serves
                // it.
                match memory.read(phys.wrapping_add(distance), &mut bytes) {
                    Ok(()) => Ok(Some(u32::from_le_bytes(bytes))),
                    // The memory of the machine holds nothing there.
                    Err(Error::Memory(_)) if distance == 0 => Err(Refused::Exception(
                        Exception::InstructionAbort(exception::EXTERNAL),
                    )),
                    // The block ends before the instruction. It is looked at
                    // again as the first of the next block.
                    Err(Error::Memory(_)) => Ok(None),
                    Err(error) => Err(Refused::Stop(Stop::Host(error.to_string()))),
                }
            },
            self.block_counts.as_mut(),
        )?;
        self.translations += 1;
        self.joins += joined.joins;
        self.side_exits += joined.sides;
        self.side.mark_code(phys);
        let lifter = &self.translator;
        let numbers = self.jit.is_some().then_some(&lifter.numbers);
        let mut compiled = BlockBox::new(&lifter.lifted, source, numbers)
            .ok_or_else(|| Refused::Stop(host("a block with too many operations")))?;
        // A write that made the page unwatched while the code was read: the
        // block holds no stamp, and runs until the next epoch.
        let held = watch.is_none_or(|word| self.memory.watch_holds(phys, word));
        compiled.stamp = stamp.filter(|_| held);
        compiled.watch = watch;
        // Its epoch ends after this run: with chaining it would not end
        // before the next check of the memory, which can be a whole run
        // away, and the bytes that it holds may be the old ones. So does
        // that of a block without a stamp in a memory that counts only the
        // writes into watched code (`Memory::code_ends`): no write that
        // changes its bytes would start a new epoch (card #1284).
        // By page, such a block goes into no cache instead
        // (`run_block_unchecked`).
        let counted = self.memory.code_ends().is_some();
        if !(self.side.by_page && counted) && (!held || (compiled.stamp.is_none() && counted)) {
            self.side.code_written = true;
        }
        compiled.epoch = self.epoch;
        Ok(compiled)
    }

    /// What the lifter reads of the CPU for a block (`Source::flags`).
    fn block_flags(&self, single: bool) -> u8 {
        let bti = self.state.system.model.extensions.contains(Extensions::BTI);
        let inline_pac = crate::helpers::pauth::inline_keys(&self.state);
        let joins = self.superblocks && self.jit.is_some();
        [
            (single, flag::SINGLE),
            (joins, flag::JOINS),
            (bti, flag::BTI),
            (inline_pac, flag::INLINE_PAC),
        ]
        .into_iter()
        .fold(0, |flags, (on, bit)| flags | if on { bit } else { 0 })
    }

    /// The bytes that the code stamp of a block at `phys` covers: from there
    /// to the end of its page, or of the RAM. A block is inside one page, so
    /// the stamp covers every byte that it can hold, and it is the same
    /// before the block is read and after.
    fn stamp_len(&self, phys: u64) -> usize {
        Self::stamp_len_of(&self.memory, phys)
    }

    fn stamp_len_of(memory: &M, phys: u64) -> usize {
        let page = 0x1000 - (phys & 0xfff);
        let ram = memory
            .ram_bounds(phys)
            .map_or(4, |(_, last)| last.saturating_sub(phys).saturating_add(1));
        page.min(ram).max(1) as usize
    }

    /// Bring the caches up to date with the memory and with the system
    /// registers, at the start of `run` and `step`: the owner of the CPU can
    /// have changed either.
    fn check_generation(&mut self) {
        self.side.mmu.sync_memory(&self.memory);
        // The owner can have written SCTLR_EL1 without `State::refresh`,
        // and the keys of pointer authentication (card 1528).
        self.state.context.strict = crate::state::strict_alignment(self.state.sctlr());
        self.state.refresh_pac();
        self.side.mmu.sync(&self.state);
        self.settle();
    }

    /// Account for the writes to the memory since the last check. The
    /// stores of this CPU moved the write generation of the memory by their
    /// count. When one of them went into a page of translated code, or the
    /// memory moved by another write that can have changed code
    /// (`memory_moved`), a new epoch starts: a block of an older epoch is
    /// used again only when the code stamp of the memory for its bytes
    /// still holds. A memory whose generation does not count writes one by
    /// one starts an epoch here every time, which is slow and correct. Where
    /// the memory names the pages of those writes, only their blocks end, and
    /// no epoch starts (`end_pages`).
    fn settle(&mut self) {
        let marks = Marks::of(&self.memory);
        let moved = marks.moved(
            self.generation,
            self.own_generation,
            self.code_ends,
            self.side.own_writes,
        );
        self.own_generation = marks.own_generation.unwrap_or(0);
        let before = std::mem::replace(&mut self.code_ends, marks.code_ends.unwrap_or(0));
        let generation = marks.generation;
        if self.side.code_written || moved {
            if self.side.code_written {
                self.jit_counts.epochs_written += 1;
            } else {
                self.jit_counts.epochs_moved += 1;
            }
            let unlinks = self.jit_unlinks();
            if let Some(ends) = self.end_pages(before) {
                self.code_ends = ends;
            } else {
                self.jit_counts.epochs_whole += 1;
                self.code_memory = self.memory.host_mapping();
                self.epoch += 1;
                // Chained code skips the check of `usable`: no link may
                // outlive the epoch in which both of its blocks were seen to
                // hold the code of the memory (3e DESIGN.md H11).
                self.unlink_all();
            }
            self.jit_counts.code_unlinks += self.jit_unlinks() - unlinks;
        }
        self.generation = generation;
        self.side.own_writes = 0;
        self.side.code_written = false;
    }

    fn jit_unlinks(&self) -> u64 {
        self.jit.as_ref().map_or(0, |jit| jit.stats.unlinks)
    }

    /// End the blocks of the pages whose code a write of any CPU or device
    /// ended since the memory counted `count` of them (macos-m1 card #3131,
    /// I1 and I4): no lookup finds them any more, no link and no entry of
    /// the jump cache leads to them, and they are freed. Every other block
    /// and the links to it stay. A block in a cache was translated under a
    /// watch word that held, so a write into its page is among them. The
    /// count reached, or `None` when the memory does not name them all:
    /// then nothing is done, and the caller looks at every block again.
    ///
    /// No compiled code of this CPU runs during the call.
    fn end_pages(&mut self, count: u64) -> Option<u64> {
        let mut pages = std::mem::take(&mut self.ended_pages);
        pages.clear();
        // The stores of this CPU, whether the memory named them yet or not.
        pages.append(&mut self.side.own_pages);
        let own = pages.len();
        if !self.side.by_page || self.code_memory != self.memory.host_mapping() {
            return None;
        }
        let ends = self.memory.code_ended_since(count, &mut pages);
        if ends.is_some() {
            let mut first = true;
            for (index, page) in pages.iter().enumerate() {
                self.end_shared_page(*page, index < own, &mut first);
                self.end_page(*page, &mut first);
            }
        }
        self.ended_pages = pages;
        ends
    }

    /// `end_pages` for the page at `address`. `first`: no page of the event
    /// had a block yet. The jump cache is emptied once for all of them.
    fn end_page(&mut self, address: u64, first: &mut bool) {
        let mut had = false;
        for cache in [&mut self.blocks, &mut self.singles] {
            let Some(blocks) = cache.pages.remove(&(address >> 12)) else {
                continue;
            };
            had = true;
            if std::mem::take(first) {
                self.chaining.links.forget();
                if let Some(jit) = &mut self.jit {
                    jit.clear_jumps();
                }
            }
            for at in blocks {
                // SAFETY: a block is in the list from `Cache::add` until just
                // before it is freed (`unlink_dropped`, and below), and its
                // box does not move. Nothing else refers to it now: the code
                // of the CPU does not run.
                let block = unsafe { &*(at as *const Compiled) };
                // Also a block that waits to be freed can have links to it.
                if let (Some(jit), Some(code)) = (&mut self.jit, &block.code)
                    && jit.current(code)
                {
                    jit.drop_links(code.address);
                }
                let key = (block.phys, block.context);
                drop(cache.take_out(at, &key));
                self.jit_counts.blocks_ended += 1;
            }
        }
        self.jit_counts.pages_ended += u64::from(had);
    }

    /// Whether the block of the cache at `index` is the one for the code at
    /// `phys` in `context`, and holds the code that the memory holds.
    #[inline(always)]
    fn usable(&mut self, single: bool, index: usize, phys: u64, context: Context) -> bool {
        let cache = if single {
            &mut self.singles
        } else {
            &mut self.blocks
        };
        let Some(block) = cache.entries[index].as_mut() else {
            return false;
        };
        if block.phys != phys || block.context != context {
            return false;
        }
        if block.epoch == self.epoch {
            return true;
        }
        // A write reached the memory since the block was last looked at.
        let phys = block.phys;
        let len = Self::stamp_len_of(&self.memory, phys);
        let stamp = self.memory.code_stamp(phys, len);
        if stamp.is_some() && stamp == block.stamp {
            block.epoch = self.epoch;
            true
        } else {
            false
        }
    }

    /// Take what does not wait for an instruction: an interrupt whose line
    /// is high and not masked. `true`: the CPU is at a vector now.
    fn asynchronous(&mut self) -> bool {
        let pc = self.state.pc();
        if let Some(interrupt) = exception::pending(&self.state, self.irq, self.fiq) {
            self.take(Cause::Interrupt(interrupt), pc);
            return true;
        }
        false
    }

    /// Run the block at the PC: one instruction when `single`, else a whole
    /// block, with the last instruction that the loop runs itself. An
    /// interrupt, a fetch that fails and then the illegal state come before
    /// the block: a PC alignment fault or an instruction abort is taken in
    /// preference to the Illegal Execution State exception, as QEMU does
    /// (its `neoverse-n1` in the lockstep of card Y2). `Err`: no block could
    /// be made.
    fn run_block(&mut self, single: bool) -> Result<(u32, Option<Halt>), Stop> {
        self.run_block_within(single, 1, None)
    }

    /// `run_block` with the budget of a run of compiled code that chains,
    /// and the link that the run before left.
    #[inline(always)]
    fn run_block_within(
        &mut self,
        single: bool,
        budget: u64,
        pending: Option<Pending>,
    ) -> Result<(u32, Option<Halt>), Stop> {
        // Only a model with BTI sets PSTATE.BTYPE (N16).
        if self.state.btype != 0 {
            return self.run_after_indirect_branch();
        }
        self.run_block_unchecked(single, budget, pending)
    }

    /// The first instruction after an indirect branch that set PSTATE.BTYPE
    /// (BTI, N16 of phase-aarch64-v8x). An interrupt, a fetch that fails
    /// and the illegal state come first and save BTYPE in the SPSR. Then,
    /// where the page of the instruction is guarded and the instruction is
    /// not compatible with BTYPE, the Branch Target exception. Else the
    /// instruction runs alone, with BTYPE held aside for an exception that
    /// it takes (`State::btype_held`): after it BTYPE is 0, or what the
    /// instruction set (a `BR`, an `ERET`).
    #[cold]
    #[inline(never)]
    fn run_after_indirect_branch(&mut self) -> Result<(u32, Option<Halt>), Stop> {
        if (self.irq || self.fiq || exception::virtual_pending(&self.state)) && self.asynchronous()
        {
            return Ok((0, Some(Halt::Taken)));
        }
        let pc = self.state.pc();
        let phys = match self.code_address() {
            Ok(phys) => phys,
            Err(Refused::Stop(stop)) => return Err(stop),
            Err(Refused::Moved) => return Ok((0, None)),
            Err(Refused::Exception(exception)) => {
                self.raise(exception, pc);
                return Ok((0, Some(Halt::Taken)));
            }
        };
        if self.state.il {
            self.raise(Exception::IllegalState, pc);
            return Ok((0, Some(Halt::Taken)));
        }
        let btype = self.state.btype;
        let guarded = self
            .side
            .mmu
            .page(&mut self.memory, pc, Kind::Execute)
            .is_ok_and(|page| page.guarded);
        let mut bytes = [0u8; 4];
        // A word that cannot be read is the block's to refuse.
        if guarded && self.memory.read(phys, &mut bytes).is_ok() {
            let bt = if self.state.context.el == 0 {
                sctlr::BT0
            } else {
                sctlr::BT1
            };
            let bt = self.state.sctlr() & bt != 0;
            if !btype_compatible(u32::from_le_bytes(bytes), btype, bt) {
                self.raise(Exception::BranchTarget(btype), pc);
                return Ok((0, Some(Halt::Taken)));
            }
        }
        self.state.btype = 0;
        self.state.btype_held = btype;
        let ran = self.run_block_unchecked(true, 1, None);
        match ran {
            // A call to the machine is an exception to a higher level and a
            // return from it: BTYPE comes back, and the next instruction is
            // checked, as on QEMU's `max` (the lockstep of card Y14). The
            // owner can also refuse the call with an exception
            // (`refuse_hypercall`), which saves the held BTYPE; the next run
            // or step drops it.
            Ok((_, Some(Halt::Stop(Stop::Hypercall { .. })))) => self.state.btype = btype,
            _ => self.state.btype_held = 0,
        }
        ran
    }

    /// `run_block_within` where PSTATE.BTYPE is 0.
    fn run_block_unchecked(
        &mut self,
        single: bool,
        budget: u64,
        mut pending: Option<Pending>,
    ) -> Result<(u32, Option<Halt>), Stop> {
        if (self.irq || self.fiq || exception::virtual_pending(&self.state)) && self.asynchronous()
        {
            return Ok((0, Some(Halt::Taken)));
        }
        let pc = self.state.pc();
        let context = self.state.context;
        let phys = match self.code_address() {
            Ok(phys) => phys,
            Err(Refused::Stop(stop)) => return Err(stop),
            Err(Refused::Moved) => return Ok((0, None)),
            Err(Refused::Exception(exception)) => {
                self.raise(exception, pc);
                return Ok((0, Some(Halt::Taken)));
            }
        };
        if !single && self.shared.is_some() {
            return self.run_shared(phys, budget, pending);
        }
        let index = Cache::index(phys);
        let mut ready = self.usable(single, index, phys, context);
        // The cache held a block of the code whose stamp failed.
        let mut stale = false;
        // A block that goes into no cache.
        let mut once = None;
        if !ready {
            let cache = if single {
                &mut self.singles
            } else {
                &mut self.blocks
            };
            stale = cache.entries[index]
                .as_ref()
                .is_some_and(|block| block.phys == phys && block.context == context);
            let revived = cache.revive(index, phys, context);
            ready = revived && self.usable(single, index, phys, context);
            stale |= revived && !ready;
        }
        if !ready {
            let started = std::time::Instant::now();
            let mails = self.side.moved;
            let translated = self.translate_away(|cpu| cpu.translate(phys, single));
            self.translation_ns += started.elapsed().as_nanos() as u64;
            // A link of before is not made after a mail (`translate_away`).
            pending = pending.filter(|_| self.side.moved == mails);
            let compiled = match translated {
                Err(Refused::Moved) => return self.run_block_unchecked(single, budget, None),
                Ok(mut compiled) => {
                    let key = (phys, context_key(context) | u64::from(single) << 32);
                    compiled.origin = if stale {
                        Origin::Invalidated
                    } else if self.translated.insert(key, ()).is_none() {
                        Origin::First
                    } else {
                        Origin::Evicted
                    };
                    compiled
                }
                Err(Refused::Stop(stop)) => return Err(stop),
                Err(Refused::Exception(exception)) => {
                    self.raise(exception, pc);
                    return Ok((0, Some(Halt::Taken)));
                }
            };
            // By page, only a block that a later write would end may stay: a
            // write raced this translation, or the memory gives no stamp for
            // the code. It runs once, and nothing leads to it (I2).
            if self.side.by_page && compiled.stamp.is_none() {
                self.jit_counts.unpublished += 1;
                once = Some(compiled);
            } else {
                let cache = if single {
                    &mut self.singles
                } else {
                    &mut self.blocks
                };
                cache.add(index, compiled);
            }
        }
        // The first instruction can be fetched: now the illegal state.
        if self.state.il {
            self.raise(Exception::IllegalState, pc);
            return Ok((0, Some(Halt::Taken)));
        }
        self.unlink_dropped();
        let cache = if single {
            &mut self.singles
        } else {
            &mut self.blocks
        };
        // A block of `once` makes no link and no exit of it chains, as one
        // of one instruction.
        let alone = single || once.is_some();
        let Some(block) = once.as_mut().or(cache.entries[index].as_mut()) else {
            return Err(host("the block cache lost a block"));
        };
        let block: *mut Compiled = &mut **block;
        if let Some(trace) = &mut self.trace {
            trace.block(pc, &self.state, self.side.log.as_mut());
        }
        // SAFETY: the block is in its cache, or in `once`, and nothing else
        // refers to it. The blocks that compiled code chains to are alive:
        // one that is freed was unlinked just above.
        let ran = unsafe { self.run_record(block, None, budget, pending, alone) };
        if self.shared.is_some() {
            self.note_full();
        }
        Ok(ran)
    }

    /// `run_block_unchecked` for a block that the CPU shares with the others
    /// (macos-m1 card #3145). `(0, None)`: nothing ran, and the loop looks
    /// again.
    fn run_shared(
        &mut self,
        phys: u64,
        budget: u64,
        pending: Option<Pending>,
    ) -> Result<(u32, Option<Halt>), Stop> {
        let pc = self.state.pc();
        let mails = self.side.moved;
        let next = match self.take_shared(phys) {
            Err(Refused::Moved) => return Ok((0, None)),
            Ok(Next::Again) => return Ok((0, None)),
            Ok(next) => next,
            Err(Refused::Stop(stop)) => return Err(stop),
            Err(Refused::Exception(exception)) => {
                self.raise(exception, pc);
                return Ok((0, Some(Halt::Taken)));
            }
        };
        // As in `run_block_unchecked`.
        let pending = pending.filter(|_| self.side.moved == mails);
        // The first instruction can be fetched: now the illegal state.
        if self.state.il {
            self.raise(Exception::IllegalState, pc);
            return Ok((0, Some(Halt::Taken)));
        }
        match next {
            Next::Block(block) => {
                let member = self.shared.as_ref().map(std::ptr::from_ref);
                // SAFETY: a record of the store lives until the CPU comes to
                // a quiet point, and so does the member.
                Ok(unsafe { self.run_record(block.cast_mut(), member, budget, pending, false) })
            }
            Next::Once(mut block) => {
                // SAFETY: nothing else refers to the block, and nothing leads
                // to it.
                let ran = unsafe { self.run_record(&mut *block, None, budget, None, true) };
                self.note_full();
                Ok(ran)
            }
            Next::Again => Ok((0, None)),
        }
    }

    /// Run `block`, with the last instruction that the loop runs itself.
    ///
    /// # Safety
    /// As for `execute`, or with `member` for `shared::execute_shared`.
    #[inline(always)]
    unsafe fn run_record(
        &mut self,
        block: *mut Compiled,
        member: Option<*const Member>,
        budget: u64,
        pending: Option<Pending>,
        alone: bool,
    ) -> (u32, Option<Halt>) {
        let terminal = self.terminal_run();
        let run = JitRun {
            jit: &mut self.jit,
            counts: &mut self.jit_counts,
            check: if self.jit_check {
                self.jit_check_runs
            } else {
                0
            },
            chaining: &mut self.chaining,
            seat: match &self.lines {
                Some(lines) => &lines.seat,
                None => &self.seat,
            },
            blocks: &raw mut self.blocks,
            buffers: &mut self.shape_buffers,
            lifter: &mut self.translator,
            terminal,
        };
        let (state, memory, side) = (&mut self.state, &mut self.memory, &mut self.side);
        side.running = Running(block);
        // SAFETY: the caller's promise.
        let ran = unsafe {
            match member {
                Some(member) => shared::execute_shared(
                    block, &*member, state, memory, side, run, pending, self.epoch, budget,
                ),
                None => execute(
                    block, state, memory, side, run, pending, self.epoch, budget, alone,
                ),
            }
        };
        self.side.running = Running(std::ptr::null());
        self.chaining
            .links
            .leave(ran.pending, (self.epoch, self.side.mmu.changes()));
        // The loop runs the last instruction at the PC that the block left.
        let terminal = ran.terminal.map(|trap| (self.state.pc(), trap));
        (ran.count, self.finish(ran.count, ran.halt, terminal))
    }

    /// What the thunk of a run needs of the CPU to run the last instruction
    /// of a block (card T3-D2). `execute` sets `seen`.
    #[inline(always)]
    fn terminal_run(&mut self) -> Terminal {
        Terminal {
            generation: self.generation,
            own_generation: self.own_generation,
            code_ends: self.code_ends,
            clock: self.clock,
            lines: self
                .lines
                .as_deref()
                .map_or(std::ptr::null(), |lines| lines as *const Lines),
            irq: self.irq,
            fiq: self.fiq,
            hooks: &raw const self.hooks,
            exceptions: &raw mut self.exceptions,
            taken: &raw mut self.taken,
            seen: std::ptr::null_mut(),
        }
    }

    /// The budget of one run of compiled code, of `left` instructions: a
    /// CPU of a machine leaves its runs at `chain` (`chain_budget`), often
    /// enough to see its timer and a kick that was lost (3e DESIGN.md H10,
    /// #1217).
    fn slice(&self, left: u64, chain: u64) -> u64 {
        if self.lines.is_some() || self.shootdown.is_some() {
            left.min(chain)
        } else {
            left
        }
    }

    /// Run the last instruction of a block that ran to its end.
    /// `count`: the instructions of the run, its last one included.
    fn finish(
        &mut self,
        count: u32,
        halt: Option<Halt>,
        terminal: Option<(u64, Trap)>,
    ) -> Option<Halt> {
        match (halt, terminal) {
            (None, Some((pc, trap))) => {
                // What a hook of the machine reads (card Z6): the loop adds
                // the count of the run after this.
                self.state.retired = self.instructions + u64::from(count);
                self.trap(pc, trap).err().map(Halt::Stop)
            }
            (Some(Halt::Raise(exception)), _) => {
                let pc = self.state.pc();
                self.raise(exception, pc);
                Some(Halt::Taken)
            }
            (halt, _) => halt,
        }
    }

    /// Run exactly one instruction, or take the interrupt or the exception
    /// that comes before it. `taken` says which.
    pub fn step(&mut self) -> Result<(), Stop> {
        self.taken = None;
        self.state.btype_held = 0;
        self.join_machine();
        self.take_mail();
        self.enter_shared();
        self.read_lines();
        self.check_generation();
        let result = self.run_block(true);
        self.settle();
        self.exit_shared();
        let (count, halt) = result?;
        self.instructions += u64::from(count);
        match halt {
            None | Some(Halt::Taken | Halt::Branch) => Ok(()),
            Some(Halt::Stop(stop)) => Err(stop),
            Some(Halt::Retry | Halt::Raise(_)) => Err(host(
                "a block of one instruction left in a way that it cannot",
            )),
        }
    }

    /// Bring the side up to date with `shootdown`, which the owner sets,
    /// and give the mailbox of the CPU its seat.
    fn join_machine(&mut self) {
        let same = match (&self.shootdown, &self.side.shootdown) {
            (Some((a, i)), Some((b, j))) => std::sync::Arc::ptr_eq(a, b) && i == j,
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.side.shootdown = self.shootdown.clone();
        }
        // The mailbox keeps its seat behind a lock that a post takes: the
        // seat is given again only when it, or the mailbox, changed
        // (#1217), not at every run.
        if let Some((shootdown, id)) = &self.shootdown {
            let seat = match &self.lines {
                Some(lines) => &lines.seat,
                None => &self.seat,
            };
            let seated = same
                && self
                    .seated
                    .as_ref()
                    .is_some_and(|now| std::sync::Arc::ptr_eq(now, seat));
            if !seated {
                shootdown.seat(*id, seat);
                self.seated = Some(seat.clone());
            }
        } else {
            self.seated = None;
        }
    }

    /// Run up to `budget` instructions and say why the loop stopped. What
    /// is left at the end and holds no whole block runs one by one, so that
    /// `Stop::Budget` comes after exactly `budget` instructions, unless a
    /// timer or the owner ends the run sooner.
    pub fn run(&mut self, budget: u64) -> Stop {
        self.run_to(budget, false)
    }

    /// `run` that ends at the last whole block that fits (macos-m1 card
    /// #3222): up to `BLOCK_INSTRUCTIONS - 1` instructions sooner. Each
    /// instruction that `run` runs alone at its end is a block of its own to
    /// compile. At least one instruction runs, also in a budget that holds
    /// no block.
    pub fn run_blocks(&mut self, budget: u64) -> Stop {
        self.run_to(budget, true)
    }

    fn run_to(&mut self, budget: u64, whole: bool) -> Stop {
        self.state.btype_held = 0;
        self.join_machine();
        if let Some((shootdown, id)) = &self.shootdown {
            shootdown.set_running(*id, true);
        }
        self.enter_shared();
        self.check_generation();
        let guest = track::enter(track::What::Guest, 0);
        let stop = self.run_inner(budget, whole);
        drop(guest);
        self.settle();
        self.exit_shared();
        if let Some((shootdown, id)) = &self.shootdown {
            shootdown.set_running(*id, false);
        }
        // Mail posted after this is taken before the next block.
        stop
    }

    /// The counter, as the run loop reads it.
    fn loop_count(&self) -> u64 {
        #[cfg(test)]
        if let Some(instructions) = self.instructions_per_tick {
            return self.instructions / instructions;
        }
        self.clock.count()
    }

    fn run_inner(&mut self, total: u64, whole: bool) -> Stop {
        let mut left = total;
        // A machine CPU leaves the loop when a timer line is due to rise,
        // so that its owner raises the interrupt then and not at the end of
        // the budget: a guest that spins until the interrupt comes waited
        // a whole budget for each (kvm-unit-tests `timer`, card C13). The
        // clock is read every `CLOCK_BLOCKS` blocks, not before each, and
        // after each run of compiled code, whose budget ends before the
        // deadline (`chain_budget`, #1217).
        let mut clocked = self.loop_count();
        let deadline = if self.lines.is_some() {
            timer::deadline(
                &self.state.system.timers,
                clocked,
                self.state.virtual_offset(),
            )
        } else {
            None
        };
        let mut chain = chain_budget(deadline.map(|d| d - clocked), self.rate);
        let mut blocks = 0u32;
        // Instructions since the clock was read: a run of compiled code
        // that chains is many blocks.
        let mut unclocked = 0u64;
        while left > 0 {
            if let Some(deadline) = deadline {
                blocks += 1;
                if blocks.is_multiple_of(CLOCK_BLOCKS) || unclocked >= chain {
                    let now = self.loop_count();
                    self.rate = learn_rate(self.rate, unclocked, now.saturating_sub(clocked));
                    clocked = now;
                    unclocked = 0;
                    if now >= deadline {
                        break;
                    }
                    chain = chain_budget(Some(deadline - now), self.rate);
                }
            }
            // Another CPU invalidated translations: no block starts before
            // this CPU has dropped them too. Code mail: another CPU wrote
            // into a page of translated code, and the blocks are looked at
            // again before one runs (H11a).
            self.take_mail();
            // The blocks that the CPUs share are full (macos-m1 card #3145).
            if let Some(member) = &self.shared
                && member.stopping()
            {
                self.stop_shared();
            }
            if self.side.code_written {
                self.settle();
            }
            // The link that the run before left, for the block that runs
            // next and no other. A block that ended just now left none.
            let pending = self.chaining.links.take();
            self.read_lines();
            // A pause or a snapshot asked the CPU to leave its run.
            if let Some(lines) = &self.lines
                && lines.leave.load(Ordering::Relaxed)
            {
                lines.leave.store(false, Ordering::SeqCst);
                break;
            }
            let context = self.state.context;
            // A PSTATE.BTYPE that the next instruction is checked against
            // (N16) takes the way of `run_block_within` too.
            let quiet = !(self.irq
                || self.fiq
                || self.state.il
                || self.state.btype != 0
                || exception::virtual_pending(&self.state));
            let fetched = if quiet {
                self.code_address().ok()
            } else {
                None
            };
            let index = fetched.map_or(0, Cache::index);
            // The common case: the TLB holds the page of the code, and the
            // block is translated and fits the budget.
            let budget = self.slice(left, chain);
            let outcome = if let Some(phys) = fetched
                && self.shared.is_none()
                && self.usable(false, index, phys, context)
                && let Some(block) = self.blocks.entries[index].as_mut()
                && u64::from(block.instructions) <= left
            {
                let block: *mut Compiled = &mut **block;
                if let Some(trace) = &mut self.trace {
                    trace.block(self.state.pc(), &self.state, self.side.log.as_mut());
                }
                let terminal = self.terminal_run();
                // SAFETY: the block is in its cache and nothing else refers
                // to it. The CPU unlinks a block before it frees it.
                let ran = unsafe {
                    execute(
                        block,
                        &mut self.state,
                        &mut self.memory,
                        &mut self.side,
                        JitRun {
                            jit: &mut self.jit,
                            counts: &mut self.jit_counts,
                            check: if self.jit_check {
                                self.jit_check_runs
                            } else {
                                0
                            },
                            chaining: &mut self.chaining,
                            seat: match &self.lines {
                                Some(lines) => &lines.seat,
                                None => &self.seat,
                            },
                            blocks: &raw mut self.blocks,
                            buffers: &mut self.shape_buffers,
                            lifter: &mut self.translator,
                            terminal,
                        },
                        pending,
                        self.epoch,
                        budget,
                        false,
                    )
                };
                self.chaining
                    .links
                    .leave(ran.pending, (self.epoch, self.side.mmu.changes()));
                let terminal = ran.terminal.map(|trap| (self.state.pc(), trap));
                (ran.count, self.finish(ran.count, ran.halt, terminal))
            } else {
                // A whole block where the budget allows one, else one
                // instruction. A block that is not translated yet can be as
                // long as `BLOCK_INSTRUCTIONS`.
                let cached = self.blocks.entries[index]
                    .as_ref()
                    .filter(|block| Some(block.phys) == fetched && block.context == context)
                    .map(|block| u64::from(block.instructions));
                let single = match cached {
                    Some(length) => length > left,
                    None => left < u64::from(BLOCK_INSTRUCTIONS),
                };
                if whole && single && left < total {
                    break;
                }
                match self.run_block_within(single, budget, pending) {
                    Ok(outcome) => outcome,
                    Err(stop) => return stop,
                }
            };
            let (count, halt) = outcome;
            self.instructions += u64::from(count);
            unclocked += u64::from(count);
            left = left.saturating_sub(u64::from(count));
            match halt {
                // `execute` turns a side exit into no halt.
                None | Some(Halt::Branch) => {}
                Some(Halt::Taken) => left = left.saturating_sub(1),
                Some(Halt::Stop(stop)) => return stop,
                Some(Halt::Raise(_)) => return host("an exception that the loop did not take"),
                Some(Halt::Retry) => {
                    // The store goes into a page of translated code. The
                    // registers are those before its instruction: run it
                    // alone, and then drop the blocks.
                    if left == 0 {
                        break;
                    }
                    match self.run_block(true) {
                        Ok((count, halt)) => {
                            self.instructions += u64::from(count);
                            left = left.saturating_sub(u64::from(count));
                            match halt {
                                Some(Halt::Stop(stop)) => return stop,
                                Some(Halt::Taken) => left = left.saturating_sub(1),
                                _ => {}
                            }
                            // The store is made: the blocks of its page
                            // are looked at again.
                            self.settle();
                        }
                        Err(stop) => return stop,
                    }
                }
            }
            if self.side.code_written {
                self.settle();
            }
            if self.timer_written {
                self.timer_written = false;
                if self.lines.is_some() {
                    break;
                }
            }
        }
        Stop::Budget
    }
}

/// Whether a bit of HCR_EL2 traps the cache, TLB or zeroing operation
/// op1:CRn:CRm:op2 (`split`) of a guest at EL1 or EL0 to EL2 (E9 of phase
/// asahi): TPU (IC IALLU, IALLUIS and IVAU, DC CVAU), TPCP (DC IVAC, CVAC,
/// CIVAC, CVAP and CVADP), TSW (DC ISW, CSW and CISW), TDZ (DC ZVA) and
/// TTLB (TLBI of EL1). An operation of EL0 that SCTLR_EL1 traps to EL1,
/// or that EL0 does not have, is left to that.
fn hyp_traps_operation(state: &State, split: (u16, u16, u16, u16), sctlr: u64) -> bool {
    let hcr = state.system.regs[reg::HCR_EL2];
    let el0 = state.context.el == 0;
    let bit = match split {
        (0, 7, 1 | 5, 0) if !el0 => sysreg::HCR_TPU,
        (3, 7, 5, 1) | (3, 7, 11, 1) if !el0 || sctlr & sctlr::UCI != 0 => sysreg::HCR_TPU,
        (0, 7, 6, 1) if !el0 => sysreg::HCR_TPCP,
        (3, 7, 10 | 12 | 13 | 14, 1) if !el0 || sctlr & sctlr::UCI != 0 => sysreg::HCR_TPCP,
        (0, 7, 6 | 10 | 14, 2) if !el0 => sysreg::HCR_TSW,
        (3, 7, 4, 1) if !el0 || sctlr & sctlr::DZE != 0 => sysreg::HCR_TDZ,
        (0, 8, _, _) if !el0 => sysreg::HCR_TTLB,
        _ => return false,
    };
    hcr & bit != 0
}

/// Whether HCR_EL2.TWI (`WFI`) or TWE (`WFE`, `wfe`) traps the instruction
/// of a guest at EL1 or EL0 to EL2 (E9 of phase asahi).
#[inline]
fn hyp_traps_wait(state: &State, wfe: bool) -> bool {
    let bit = if wfe {
        sysreg::HCR_TWE
    } else {
        sysreg::HCR_TWI
    };
    state.context.guest && state.system.regs[reg::HCR_EL2] & bit != 0
}

/// The ISS bits 24 to 14 of a data abort of stage 2 (E9 of phase asahi),
/// shifted down by 14, for the instruction `word`: ISV, SAS (the size),
/// SSE (sign extended), SRT (the register), SF (a 64-bit register) and AR
/// (acquire or release), for a load or a store of one general register
/// with no write back: the forms with an unsigned offset, an unscaled
/// offset, a register offset, the unprivileged forms, and `LDAR` and
/// `STLR`. 0 (ISV clear) for every other instruction.
pub fn access_syndrome(word: u32) -> u32 {
    let size = word >> 30;
    let opc = (word >> 22) & 3;
    let rt = word & 31;
    let plain = word & 0x3f00_0000 == 0x3900_0000
        || (word & 0x3f20_0000 == 0x3800_0000 && matches!((word >> 10) & 3, 0 | 2))
        || word & 0x3f20_0c00 == 0x3820_0800;
    let ordered = word & 0x3fff_fc00 == 0x08df_fc00 || word & 0x3fff_fc00 == 0x089f_fc00;
    let (sse, sf, ar) = if plain {
        match (opc, size) {
            (0 | 1, _) => (0, u32::from(size == 3), 0),
            (2, 0..=2) => (1, 1, 0),
            (3, 0 | 1) => (1, 0, 0),
            // PRFM and what is not allocated.
            _ => return 0,
        }
    } else if ordered {
        (0, u32::from(size == 3), 1)
    } else {
        return 0;
    };
    1 << 10 | size << 8 | sse << 7 | rt << 2 | sf << 1 | ar
}

/// Whether the register of `row` is one of the generic timer's, whose write
/// the owner of a machine CPU must see at once (`Cpu::timer_written`).
fn timer_row(row: usize) -> bool {
    // CNTVOFF_EL2 moves the deadline of the virtual timer (E9 of phase
    // asahi).
    row == reg::CNTVOFF_EL2
        || matches!(
            sysreg::ROWS[row].kind,
            sysreg::Kind::Special(
                sysreg::Special::TimerControl(_)
                    | sysreg::Special::TimerCompare(_)
                    | sysreg::Special::TimerValue(_)
            )
        )
}

/// Whether an access of the register of `row` reads the system counter.
fn counted(row: usize) -> bool {
    matches!(
        sysreg::ROWS[row].kind,
        sysreg::Kind::Special(
            sysreg::Special::Counter
                | sysreg::Special::TimerControl(_)
                | sysreg::Special::TimerValue(_)
        )
    )
}

/// An `MRS` or `MSR` of `encoding`, a register of SPRR and GXF, as the loop
/// and the thunk both run it: a write can change the rights of the
/// translation, which the TLB then takes. `None`: not one of them, or a model
/// without them. `Err`: the access is undefined here, and nothing changed.
fn guarded_register(
    state: &mut State,
    side: &mut Side,
    encoding: u16,
    rt: u8,
    write: bool,
) -> Option<Result<(), Exception>> {
    let value = match rt {
        31 => 0,
        n => state.x(usize::from(n)),
    };
    let Some(read) = crate::gxf::access(state, encoding, write.then_some(value))? else {
        return Some(Err(Exception::Undefined));
    };
    if write {
        side.mmu.sync(state);
    } else if rt != 31 {
        state.set_x(usize::from(rt), read);
    }
    Some(Ok(()))
}

/// `MSR` (`write`) or `MRS` of the register of `row`, which `sysreg::check`
/// let through, with the system counter of `clock` and the interrupt lines
/// `irq` and `fiq`: what the loop and the thunk (card T3-D2) both run. The
/// counter is read only for a register that reads it: a read of the host
/// clock and a division of 128 bits, at every `MRS` of `SP_EL0` or `DAIF`
/// of a kernel otherwise (card T3-D2).
fn access_register(
    state: &mut State,
    side: &mut Side,
    (clock, irq, fiq): (&Clock, bool, bool),
    row: usize,
    rt: u8,
    write: bool,
) {
    let environment = &Environment {
        count: if counted(row) { clock.count() } else { 0 },
        irq,
        fiq,
    };
    if write {
        let value = match rt {
            31 => 0,
            n => state.x(usize::from(n)),
        };
        sysreg::write(row, state, environment, value);
        state.refresh();
        side.mmu.sync(state);
    } else if rt != 31 {
        let value = sysreg::read(row, state, environment);
        state.set_x(usize::from(rt), value);
    }
}

/// `MSR` of a PSTATE field with an immediate: what the loop and the thunk
/// (card T3-D2) both run.
/// `BR` (`link` false) or `BLR` to `target`, the value of the register
/// `rn` (checked, for a branch of pointer authentication), at `pc`, on a
/// CPU model with BTI (N16 of phase-aarch64-v8x). `guarded`: the page of
/// the branch is guarded. PSTATE.BTYPE takes the kind of the branch: 2 for
/// `BLR`, 1 for `BR` with X16 or X17 or from a page that is not guarded,
/// and 3 for any other `BR`. The target drops its tag as the lifted form
/// does (card C8), and `BLR` reads it before it writes X30.
pub fn branch_register(state: &mut State, pc: u64, rn: u8, target: u64, link: bool, guarded: bool) {
    if link {
        state.slots[slot::X0 + 30] = u128::from(pc.wrapping_add(4));
    }
    state.btype = if link {
        2
    } else if rn == 16 || rn == 17 || !guarded {
        1
    } else {
        3
    };
    let target = state.untagged(target);
    state.set_pc(target);
}

/// Whether the instruction `word` may be the first after an indirect
/// branch that set PSTATE.BTYPE to `btype`, in a guarded page (N16). `bt`:
/// SCTLR.BT0 or BT1 of the current level is set. `BTI c` takes a call
/// (`BLR`, and `BR` with X16 or X17), `BTI j` a jump (any `BR`), `BTI jc`
/// both, and `BTI` alone neither. `PACIASP` and `PACIBSP` are a `BTI c`,
/// and also take `BR` from another register while `bt` is clear. `BRK` and
/// `HLT` take every kind, so that a breakpoint can sit there.
pub fn btype_compatible(word: u32, btype: u8, bt: bool) -> bool {
    // BRK and HLT.
    if word & 0xffe0_001f == 0xd420_0000 || word & 0xffe0_001f == 0xd440_0000 {
        return true;
    }
    // The hint space: CRm:op2 in the bits 11 to 5.
    if word & 0xffff_f01f != 0xd503_201f {
        return false;
    }
    let (call, jump, other) = match (word >> 5) & 0x7f {
        // BTI c, BTI j, BTI jc.
        34 => (true, false, false),
        36 => (false, true, true),
        38 => (true, true, true),
        // PACIASP, PACIBSP.
        25 | 27 => (true, true, !bt),
        _ => return false,
    };
    match btype {
        1 => call || jump,
        2 => call,
        3 => other,
        _ => true,
    }
}

fn pstate(state: &mut State, field: PstateField, immediate: u8) -> Result<(), Exception> {
    let el0 = state.context.el == 0;
    match field {
        PstateField::SpSel if el0 => return Err(Exception::Undefined),
        PstateField::SpSel => state.context.sp_sel = immediate & 1 != 0,
        PstateField::DaifSet | PstateField::DaifClr => {
            if el0 && state.sctlr() & sctlr::UMA == 0 {
                // op0 0, op1 3, CRn 4, CRm the immediate, Rt 31, a write.
                // QEMU reports op1 in the place of op2 and op2 in the
                // place of op1 for this form (the lockstep of card C6
                // found ESR_EL1 0x620793f6 for `MSR DAIFSet, #11`). We
                // follow it (DESIGN.md P2, U1).
                let op2 = if field == PstateField::DaifSet { 6 } else { 7 };
                let iss = 3 << 17 | op2 << 14 | 4 << 10 | 31 << 5 | u32::from(immediate) << 1;
                return Err(Exception::SystemTrap(iss));
            }
            if field == PstateField::DaifSet {
                state.daif |= immediate;
            } else {
                state.daif &= !immediate;
            }
        }
        // PAN and UAO (N1, N6): EL1 only, on a CPU model that has them. The
        // caller tells the TLB of PAN.
        PstateField::Pan | PstateField::Uao => {
            let extension = if field == PstateField::Pan {
                sysreg::Extensions::PAN
            } else {
                sysreg::Extensions::UAO
            };
            if el0 || !state.system.model.extensions.contains(extension) {
                return Err(Exception::Undefined);
            }
            if field == PstateField::Pan {
                state.pan = immediate & 1 != 0;
            } else {
                state.uao = immediate & 1 != 0;
                state.refresh();
            }
        }
        // At EL0 too. The bit is CRm<0> (phase-aarch64-v8x N9, N13).
        PstateField::Dit if !sysreg::DIT.holds(&state.system) => return Err(Exception::Undefined),
        PstateField::Dit => state.dit = immediate & 1 != 0,
        PstateField::Ssbs if !sysreg::SSBS2.holds(&state.system) => {
            return Err(Exception::Undefined);
        }
        PstateField::Ssbs => state.ssbs = immediate & 1 != 0,
    }
    Ok(())
}

/// `SYS` (or `SYSL` when `read`) of the operation op1:CRn:CRm:op2 with
/// the register `rt`: a cache, TLB or address translation operation.
/// What the loop and the thunk (card T3-D2) both run. `None`: an operation
/// that this CPU does not have, which changed nothing. The inner `Err`: the
/// exception that it takes.
fn operation<M: Memory>(
    state: &mut State,
    side: &mut Side,
    memory: &mut M,
    encoding: u16,
    rt: u8,
    read: bool,
) -> Result<Option<Result<(), Exception>>, Stop> {
    let el0 = state.context.el == 0;
    let el2 = state.context.el == 2;
    // The SCTLR of the regime that EL0 runs in (E4 of phase asahi).
    let sctlr = state.sctlr();
    let tge = state.system.regs[reg::HCR_EL2] & sysreg::HCR_TGE != 0;
    // The regime of the EL1 forms of TLBI and AT: EL2&0 at EL2 while TGE
    // is set (E6 of phase asahi).
    let el1_regime = if el2 && tge {
        Regime::El20
    } else {
        Regime::El10
    };
    let extensions = state.system.model.extensions;
    let has = |extension: sysreg::Extensions| extensions.contains(extension);
    let value = match rt {
        31 => 0,
        n => state.x(usize::from(n)),
    };
    // op0 of a `SYS` is 1.
    let trapped = Exception::SystemTrap(sysreg::trap_iss(0x4000 | encoding, rt.into(), !read));
    let split = (
        encoding >> 11 & 7,
        encoding >> 7 & 15,
        encoding >> 3 & 15,
        encoding & 7,
    );
    // HCR_EL2.FB: the invalidations of the TLB of a guest at EL1 reach
    // every CPU (E9 of phase asahi).
    let forced =
        state.context.guest && !el0 && state.system.regs[reg::HCR_EL2] & sysreg::HCR_FB != 0;
    let done = match split {
        _ if read => None,
        // The bits of HCR_EL2 that trap a cache, TLB or zeroing operation
        // of a guest to EL2 (E9 of phase asahi), after the controls of EL1
        // that trap one of EL0 there.
        _ if state.context.guest && hyp_traps_operation(state, split, sctlr) => Some(Err(
            Exception::SystemTrapEl2(sysreg::trap_iss(0x4000 | encoding, rt.into(), !read)),
        )),
        // IC IALLUIS and IALLU, DC IVAC, ISW, CSW and CISW: the caches
        // of this CPU hold nothing that an operation could drop. The
        // blocks follow the memory by their code stamps.
        (0, 7, 1 | 5, 0) | (0, 7, 6, 1 | 2) | (0, 7, 10 | 14, 2) if !el0 => Some(Ok(())),
        // IC IVAU, DC CVAC, CVAU and CIVAC, and DC CVAP and CVADP on a CPU
        // with DPB and DPB2 (N7): EL0 runs them with SCTLR_EL1.UCI. The
        // memory of the machine is the point of persistence.
        (3, 7, 5, 1) | (3, 7, 10 | 11 | 14, 1) => Some(if el0 && sctlr & sctlr::UCI == 0 {
            Err(trapped)
        } else {
            Ok(())
        }),
        (3, 7, crm @ (12 | 13), 1)
            if has(if crm == 12 {
                sysreg::Extensions::DPB
            } else {
                sysreg::Extensions::DPB2
            }) =>
        {
            Some(if el0 && sctlr & sctlr::UCI == 0 {
                Err(trapped)
            } else {
                // Unlike the cleans to the point of coherency, these
                // translate their address and fault as a read of the cache
                // line, its first byte in FAR_EL1, without the cache
                // maintenance bit, as on QEMU's `neoverse-n1` and `max`
                // (the lockstep of card Y6). The line is CTR_EL0.DminLine.
                let ctr = state.system.regs[sysreg::index("CTR_EL0")];
                let line = 4u64 << ((ctr >> 16) & 15);
                match side.mmu.translate(memory, value, Kind::Read, el0) {
                    Ok(_) => Ok(()),
                    Err(Miss::Fault(fault)) => Err(Exception::of_data_fault(
                        fault,
                        false,
                        false,
                        value & !(line - 1),
                    )),
                    Err(Miss::Host(message)) => return Err(Stop::Host(message)),
                }
            })
        }
        // CFP, DVP and CPP RCTX on a CPU with SPECRES (N14): this CPU
        // predicts nothing that they could restrict. EL0 runs them with
        // SCTLR_EL1.EnRCTX.
        (3, 7, 3, 4 | 5 | 7) if has(sysreg::Extensions::SPECRES) => {
            Some(if el0 && sctlr & sctlr::ENRCTX == 0 {
                Err(trapped)
            } else {
                Ok(())
            })
        }
        // DC ZVA: EL0 runs it with SCTLR_EL1.DZE.
        (3, 7, 4, 1) => Some(if el0 && sctlr & sctlr::DZE == 0 {
            Err(trapped)
        } else {
            // The instruction runs alone, so its store is made.
            match side.zero(memory, value, el0, true) {
                Ok(()) | Err(Unstored::Retry) => Ok(()),
                Err(Unstored::Fault(fault) | Unstored::ReadFault(fault)) => match fault {
                    Fault::Abort(fault, address) => {
                        Err(Exception::of_data_fault(fault, true, false, address))
                    }
                    Fault::Host(message) => return Err(Stop::Host(message)),
                },
            }
        }),
        // AT S1E1R, S1E1W, S1E0R and S1E0W: the result is in PAR_EL1. And
        // AT S1E1RP and S1E1WP on a CPU with PAN2 (N1): as S1E1R and S1E1W
        // with PSTATE.PAN.
        // On a model with EL2 (E6 of phase asahi): AT S1E2R and S1E2W in
        // the regime EL2&0, and AT S12E1R, S12E1W, S12E0R and S12E0W, which
        // with no stage 2 (E9) are the stage 1 of EL1&0.
        (op1 @ (0 | 4), 7, crm @ (8 | 9), op2)
            if (op1 == 0
                && !el0
                && op2 <= 3
                && (crm == 8 || (op2 < 2 && has(sysreg::Extensions::PAN2))))
                || (op1 == 4 && el2 && crm == 8 && op2 != 2 && op2 != 3) =>
        {
            let kind = if op2 & 1 == 0 {
                Kind::Read
            } else {
                Kind::Write
            };
            let (regime, user) = match (op1, op2) {
                (0, _) => (el1_regime, op2 & 2 != 0),
                (_, 0 | 1) => (Regime::El20, false),
                _ => (Regime::El10, op2 & 2 != 0),
            };
            let pan = crm == 9 && state.pan;
            let need = mmu::needed(kind, user) | if pan { mmu::PAN } else { 0 };
            let controls = if regime == side.mmu.regime() {
                *side.mmu.controls()
            } else {
                mmu::Controls::of(state, regime)
            };
            // With stage 2 on (E9 of phase asahi) the S12 forms translate
            // through both stages, and the S1 forms give the IPA, their walk
            // reading its descriptors through stage 2. A fault of stage 2 at
            // such a descriptor is an exception to EL2 when a guest at EL1
            // asks, and a result when EL2 does.
            let both = op1 == 4 && op2 >= 4;
            let walked = Mmu::walk_stages_with(&controls, memory, value, false, both);
            let walked = match walked {
                // A fault of stage 2 at the output of stage 1 comes after the
                // permission fault of stage 1.
                Err(Miss::Fault(mmu::Fault {
                    stage2: Some(stage2),
                    ..
                })) if !stage2.s1ptw && !mmu::allows(stage2.s1_flags, need) => Err(Miss::Fault(
                    mmu::Fault::new(mmu::FaultKind::Permission, stage2.s1_level),
                )),
                other => other,
            };
            let par = match walked {
                // E0PD (N15): the result of an EL0 translation is the fault
                // at level 0.
                _ if user && controls.e0pd_faults(controls.untagged(value, false)) => {
                    mmu::par_fault(mmu::Fault::new(mmu::FaultKind::Translation, 0))
                }
                Ok(page) if mmu::allows(page.flags, need) => mmu::par_of(&page),
                // Both stages together refuse it: the stage that does.
                Ok(_) if both && controls.stage2.is_some() => {
                    match Mmu::permission_fault(&controls, memory, value, kind, need) {
                        Ok(fault) | Err(Miss::Fault(fault)) => mmu::par_fault(fault),
                        Err(Miss::Host(message)) => return Err(Stop::Host(message)),
                    }
                }
                Ok(page) => mmu::par_fault(mmu::Fault::new(mmu::FaultKind::Permission, page.level)),
                // A fault of stage 2 at a descriptor of stage 1, for a guest
                // at EL1: EL2 takes it.
                Err(Miss::Fault(
                    fault @ mmu::Fault {
                        stage2: Some(mmu::Stage2Fault { s1ptw: true, .. }),
                        ..
                    },
                )) if !el2 => {
                    return Ok(Some(Err(Exception::of_data_fault(
                        fault, true, true, value,
                    ))));
                }
                // A descriptor that the memory does not hold is an
                // exception and no result: QEMU takes the abort.
                Err(Miss::Fault(fault)) if fault.kind == mmu::FaultKind::ExternalOnWalk => {
                    // The abort of an address translation instruction says
                    // "write", also for a read.
                    return Ok(Some(Err(Exception::of_data_fault(
                        fault, true, true, value,
                    ))));
                }
                Err(Miss::Fault(fault)) => mmu::par_fault(fault),
                Err(Miss::Host(message)) => return Err(Stop::Host(message)),
            };
            state.system.regs[reg::PAR_EL1] = par;
            Some(Ok(()))
        }
        // TLBI of the EL1&0 regime by range (N11): CRm 6 on this CPU, 2
        // for the Inner and 5 for the Outer Shareable domain, op2 the kind
        // as below.
        (op1 @ (0 | 4), 8, crm @ (2 | 5 | 6), op2 @ (1 | 3 | 5 | 7))
            if has(sysreg::Extensions::TLBI_RANGE)
                && ((op1 == 0 && !el0) || (op1 == 4 && el2 && op2 & 2 == 0)) =>
        {
            let asid = (value >> 48) as u16;
            let invalidation = Invalidation::Range {
                argument: value,
                asid: (op2 & 2 == 0).then_some(asid),
                regime: if op1 == 4 { Regime::El20 } else { el1_regime },
            };
            side.invalidate(invalidation);
            if crm != 6 || (forced && op1 == 0) {
                side.broadcast(Some(invalidation));
            }
            Some(Ok(()))
        }
        // TLBI of the EL1&0 regime, on this CPU (CRm 7) or on all of
        // them (CRm 3, the Inner Shareable domain, and CRm 1, the Outer
        // Shareable one, on a CPU with it, N11): the second kind goes to
        // the other CPUs of the machine too.
        (0, 8, crm @ (1 | 3 | 7), op2)
            if !el0 && (crm != 1 || has(sysreg::Extensions::TLBI_OS)) =>
        {
            let asid = (value >> 48) as u16;
            let invalidation = match op2 {
                // VMALLE1.
                0 => Invalidation::All,
                // VAE1 and VALE1: one address of one ASID.
                1 | 5 => Invalidation::Page {
                    argument: value,
                    asid: Some(asid),
                    regime: el1_regime,
                },
                // ASIDE1.
                2 => Invalidation::Asid(asid, el1_regime),
                // VAAE1 and VAALE1: one address of every ASID.
                3 | 7 => Invalidation::Page {
                    argument: value,
                    asid: None,
                    regime: el1_regime,
                },
                _ => return Ok(None),
            };
            side.invalidate(invalidation);
            if crm != 7 || forced {
                side.broadcast(Some(invalidation));
            }
            Some(Ok(()))
        }
        // TLBI of EL2 on a model with EL2 (E6 of phase asahi), on this CPU
        // (CRm 7) or on all of them (CRm 3, and CRm 1 with TLBI_OS):
        // ALLE2, VAE2 and VALE2 for the regime EL2&0, which has ASIDs with
        // E2H set; ALLE1 and VMALLS12E1 for every entry of EL1&0, of every
        // VMID, more than must go (E9).
        (4, 8, crm @ (1 | 3 | 7), op2 @ (0 | 1 | 4 | 5 | 6))
            if el2 && (crm != 1 || has(sysreg::Extensions::TLBI_OS)) =>
        {
            let asid = (value >> 48) as u16;
            let invalidation = match op2 {
                1 | 5 => Invalidation::Page {
                    argument: value,
                    asid: Some(asid),
                    regime: Regime::El20,
                },
                4 | 6 => Invalidation::Regime(Regime::El10),
                _ => Invalidation::All,
            };
            side.invalidate(invalidation);
            if crm != 7 {
                side.broadcast(Some(invalidation));
            }
            Some(Ok(()))
        }
        // The forms by IPA (E9 of phase asahi): IPAS2E1 and IPAS2LE1 on this
        // CPU (CRm 4) and on all (CRm 0, and the OS forms CRm 4 op2 0 and
        // 4), and their range forms (op2 2, 3, 6 and 7). An entry of the TLB
        // of EL1&0 holds both stages together and has no IPA to be found
        // by: each drops every entry of EL1&0, more than must go.
        (4, 8, crm @ (0 | 4), op2)
            if el2
                && match (crm, op2) {
                    (_, 1 | 5) => true,
                    (_, 2 | 6) => has(sysreg::Extensions::TLBI_RANGE),
                    (4, 0 | 4) => has(sysreg::Extensions::TLBI_OS),
                    (4, 3 | 7) => {
                        has(sysreg::Extensions::TLBI_RANGE) && has(sysreg::Extensions::TLBI_OS)
                    }
                    _ => false,
                } =>
        {
            let invalidation = Invalidation::Regime(Regime::El10);
            side.invalidate(invalidation);
            if !(crm == 4 && matches!(op2, 1 | 2 | 5 | 6)) {
                side.broadcast(Some(invalidation));
            }
            Some(Ok(()))
        }
        _ => None,
    };
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flags;
    use crate::state::slot;
    use vmlab_hv_tcg::FlatMemory;

    const BASE: u64 = 0x4000_0000;

    fn cpu(words: &[u32]) -> Cpu<FlatMemory> {
        let mut data = vec![0u8; 0x2000];
        for (index, word) in words.iter().enumerate() {
            data[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
        }
        Cpu::new(FlatMemory::new(BASE, data), State::reset(BASE))
    }

    /// Card #3201: nothing in the environment is the shared store of the
    /// `apple-m1` alone, and `0` turns it off.
    #[test]
    fn the_shared_store_is_on_for_the_apple_m1_until_the_switch_turns_it_off() {
        for value in [None, Some("1"), Some("on"), Some("true"), Some("")] {
            assert_eq!(Sharing::of(value), Sharing::Apple, "{value:?}");
        }
        for value in ["0", "off", "false"] {
            assert_eq!(Sharing::of(Some(value)), Sharing::Off, "{value}");
        }
        assert_eq!(Sharing::of(Some("all")), Sharing::All);
    }

    // add x0, x0, #1 ; subs x1, x1, #1 ; b.ne -8
    const LOOP: [u32; 3] = [0x9100_0400, 0xf100_0421, 0x54ff_ffc1];

    /// E9 of phase asahi: the syndrome of the access of a fault of stage 2,
    /// for the plain loads and stores of one register only.
    #[test]
    fn the_access_syndrome_names_the_size_the_register_and_the_sign() {
        // ldr x4, [x3]: ISV, SAS 3, SRT 4, SF.
        assert_eq!(
            access_syndrome(0xf940_0064),
            1 << 10 | 3 << 8 | 4 << 2 | 1 << 1
        );
        // strb w2, [x1, #3]: SAS 0, SRT 2.
        assert_eq!(access_syndrome(0x3900_0c22), 1 << 10 | 2 << 2);
        // ldrsh x5, [x0]: SAS 1, SSE, SF.
        assert_eq!(
            access_syndrome(0x7980_0005),
            1 << 10 | 1 << 8 | 1 << 7 | 5 << 2 | 1 << 1
        );
        // ldrsw x1, [x0, x2]: the register offset form, SAS 2, SSE, SF.
        assert_eq!(
            access_syndrome(0xb8a2_6801),
            1 << 10 | 2 << 8 | 1 << 7 | 1 << 2 | 1 << 1
        );
        // ldur w7, [x0, #-4]: the unscaled form, SAS 2.
        assert_eq!(access_syndrome(0xb85f_c007), 1 << 10 | 2 << 8 | 7 << 2);
        // ldar x1, [x0]: AR.
        assert_eq!(
            access_syndrome(0xc8df_fc01),
            1 << 10 | 3 << 8 | 1 << 2 | 1 << 1 | 1
        );
        // ldr x1, [x0], #8 (write back), ldp, ldr q1, prfm: none.
        for word in [0xf840_8401u32, 0xa940_0801, 0x3dc0_0001, 0xf980_0000] {
            assert_eq!(access_syndrome(word), 0, "{word:#x}");
        }
    }

    /// 3e card J7: a store of compiled code into a page that another CPU
    /// holds code of waits for that CPU (J7c). An invalidation of the TLB
    /// that the waiting CPU takes then ends its chained run, so that the
    /// next run empties the jump cache; without one the run goes on. The
    /// other CPU is a thread that answers the mailbox: it posts
    /// `TLBI VMALLE1IS` while the store waits, with the kick of the post
    /// sent to another seat, and then takes the code mail.
    ///
    /// Card #3755: it answers only when CPU 0 has left its loop, which is
    /// when it waits (card #3672). An answer between the post of CPU 0 and
    /// its first look at the mailbox leaves it nothing to wait for: it takes
    /// no mail there, and the run goes on. A CPU that posts a `TLBI` in that
    /// time waits for CPU 0, which this thread does not.
    ///
    /// Card #1580: the translations of the first run post `CodePage` mail
    /// to CPU 1, which does not run then and so is not waited for. That
    /// mail is taken before the thread starts: else the thread can take it
    /// before the store posts the code mail. The thread hands its mail back
    /// and leaves its loop, so that a wrong mail fails the test and does
    /// not leave CPU 0 waiting for a CPU that is gone.
    #[test]
    fn a_tlbi_taken_while_a_store_waits_ends_the_chained_run() {
        use crate::shootdown::{Invalidation, Shootdown};
        use std::sync::Arc;
        const PAGE: u64 = BASE + 0x1000;
        let runs = |tlbi: bool| -> u64 {
            // str w1, [x2] ; b -4
            let mut cpu = cpu(&[0xb900_0041, 0x17ff_ffff]);
            cpu.set_jit(true).unwrap();
            cpu.set_chaining(true).unwrap();
            let shootdown = Arc::new(Shootdown::new(2));
            cpu.shootdown = Some((shootdown.clone(), 0));
            cpu.state.set_x(2, PAGE);
            // Compiled and linked, with the page of the store unwatched.
            assert_eq!(cpu.run(200), Stop::Budget);
            let before = cpu.jit_counts().compiled_runs;
            // The CodePage mail of those translations.
            assert!(shootdown.take(1).is_some_and(|mail| !mail.code));
            // The other CPU translated code in the page and runs.
            assert!(cpu.memory.watch_code(PAGE).is_some());
            shootdown.set_running(1, true);
            let other = std::thread::spawn({
                let shootdown = shootdown.clone();
                move || {
                    let started = std::time::Instant::now();
                    let waits = || shootdown.has_mail(1) && !shootdown.is_running(0);
                    while !waits() && started.elapsed().as_secs() < 30 {
                        std::hint::spin_loop();
                    }
                    let waited = waits();
                    if tlbi {
                        // The post kicks the seat of the CPU too, and so
                        // ends its run by itself. Without that kick only
                        // the thunk sees the invalidation (a kick can be
                        // lost, J7a).
                        shootdown.seat(0, &Arc::new(jit::seat::Seat::new()));
                        // CPU 0 takes it when its wait is over.
                        shootdown.post(1, Invalidation::All);
                    }
                    // In all cases, so that CPU 0 comes to its end.
                    let mail = shootdown.take(1);
                    shootdown.set_running(1, false);
                    (waited, mail)
                }
            });
            assert_eq!(cpu.run(2000), Stop::Budget);
            let (waited, mail) = other.join().unwrap();
            assert!(waited, "CPU 0 did not wait for the other CPU");
            assert!(mail.is_some_and(|mail| mail.code), "the code mail");
            assert_eq!(cpu.jit_counts().machine.code_mails, 1);
            cpu.jit_counts().compiled_runs - before
        };
        let quiet = runs(false);
        assert_eq!(runs(true), quiet + 1, "the run after the TLBI");
    }

    /// 3e card T3-D4: a CPU inside a device access of a block is out of
    /// its run loop, so a TLBI that another CPU posts then finds no CPU to
    /// wait for, and the CPU takes the invalidation when the device
    /// returns, before the block goes on. In the interpreter and in
    /// compiled code. The device posts from CPU 0 while it serves the load
    /// of CPU 1, single-threaded.
    #[test]
    fn a_cpu_inside_a_device_access_is_not_waited_for_and_takes_its_mail_after() {
        use crate::shootdown::{Invalidation, Shootdown};
        use std::sync::Arc;
        use vmlab_hv_tcg::{CodeStamp, HostPage, Quiesce};
        const DEVICE: u64 = 0x0900_0000;
        struct Device {
            flat: FlatMemory,
            shootdown: Arc<Shootdown>,
            /// For each device read: whether CPU 0 found a CPU to wait for,
            /// and whether CPU 1 had the mail.
            seen: Vec<(bool, bool)>,
        }
        impl Memory for Device {
            fn read(&mut self, address: u64, bytes: &mut [u8]) -> vmlab_hv_tcg::Result<()> {
                if !(DEVICE..DEVICE + 0x1000).contains(&address) {
                    return self.flat.read(address, bytes);
                }
                self.shootdown.post(0, Invalidation::All);
                self.seen
                    .push((self.shootdown.outstanding(0), self.shootdown.has_mail(1)));
                bytes.copy_from_slice(&0x5a5a_5a5a_u32.to_le_bytes()[..bytes.len()]);
                Ok(())
            }
            fn read_device(
                &mut self,
                address: u64,
                bytes: &mut [u8],
                quiesce: &mut dyn Quiesce,
            ) -> vmlab_hv_tcg::Result<()> {
                if !(DEVICE..DEVICE + 0x1000).contains(&address) {
                    return self.flat.read(address, bytes);
                }
                quiesce.leave();
                let result = self.read(address, bytes);
                quiesce.enter();
                result
            }
            fn write(&mut self, address: u64, bytes: &[u8]) -> vmlab_hv_tcg::Result<()> {
                self.flat.write(address, bytes)
            }
            fn generation(&self) -> u64 {
                self.flat.generation()
            }
            fn code_stamp(&self, address: u64, len: usize) -> Option<CodeStamp> {
                self.flat.code_stamp(address, len)
            }
            fn ram_bounds(&self, address: u64) -> Option<(u64, u64)> {
                self.flat.ram_bounds(address)
            }
            fn load_reserved(
                &mut self,
                address: u64,
                bytes: &mut [u8],
            ) -> vmlab_hv_tcg::Result<u64> {
                self.flat.load_reserved(address, bytes)
            }
            fn store_conditional(
                &mut self,
                address: u64,
                bytes: &[u8],
                generation: u64,
            ) -> vmlab_hv_tcg::Result<bool> {
                self.flat.store_conditional(address, bytes, generation)
            }
            fn transaction_lock(&self) -> Option<std::sync::Arc<parking_lot::ReentrantMutex<()>>> {
                self.flat.transaction_lock()
            }
            fn host_page(&mut self, page: u64) -> Option<HostPage> {
                self.flat.host_page(page)
            }
            fn host_mapping(&self) -> Option<(u64, u64)> {
                self.flat.host_mapping()
            }
            fn watch_code(&mut self, address: u64) -> Option<u32> {
                self.flat.watch_code(address)
            }
            fn watch_holds(&self, address: u64, word: u32) -> bool {
                self.flat.watch_holds(address, word)
            }
            fn wrote_straight(&mut self, address: u64, len: usize) {
                self.flat.wrote_straight(address, len)
            }
            fn ended_code(&self) -> u64 {
                self.flat.ended_code()
            }
        }
        for jit in [false, true] {
            let shootdown = Arc::new(Shootdown::new(2));
            let mut data = vec![0u8; 0x2000];
            // ldr w1, [x2] ; b .
            for (index, word) in [0xb940_0041_u32, 0x1400_0000].iter().enumerate() {
                data[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
            }
            let device = Device {
                flat: FlatMemory::new(BASE, data),
                shootdown: shootdown.clone(),
                seen: Vec::new(),
            };
            let mut cpu = Cpu::new(device, State::reset(BASE));
            cpu.set_jit(jit).unwrap();
            cpu.shootdown = Some((shootdown.clone(), 1));
            cpu.state.set_x(2, DEVICE);
            // The block is translated (and compiled) by a first run.
            assert_eq!(cpu.run(100), Stop::Budget);
            assert!(!shootdown.has_mail(1));
            // Then it runs whole, and no block head follows it in the run:
            // the mail is taken after the device or not at all.
            cpu.memory.seen.clear();
            cpu.state.set_x(1, 0);
            cpu.state.set_pc(BASE);
            let compiled = cpu.jit_counts().compiled_runs;
            assert_eq!(cpu.run(2), Stop::Budget);
            assert_eq!(cpu.state.x(1), 0x5a5a_5a5a, "jit {jit}");
            // CPU 0 had nobody to wait for, and the mail was there.
            assert_eq!(cpu.memory.seen, [(false, true)], "jit {jit}");
            // CPU 1 took it when the device returned.
            assert!(!shootdown.has_mail(1), "jit {jit}");
            // In compiled code when the JIT is on.
            assert_eq!(cpu.jit_counts().compiled_runs > compiled, jit);
        }
    }

    /// 3e card J13: the inline forms of `ADD`, `SUB`, `CMEQ`, `CMTST` and
    /// `REV` of vectors, and the crypto helpers with their words in
    /// registers, give what the lane helper and the crypto function give,
    /// in the interpreter and in compiled code, for every arrangement.
    #[test]
    fn inline_lanes_and_register_helpers_give_what_the_helpers_give() {
        use crate::helpers::crypto::{Crypto, crypto};
        use crate::helpers::simd::{Code as Lanes, Op as LaneOp, eval};
        let mut seed = 0x3e_0013_u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        // A vector, and one that has some lanes of it, for the compares.
        let mut vector = |bits: u32| -> (u128, u128) {
            let a = u128::from(next()) | u128::from(next()) << 64;
            let kind = next() % 4;
            let a = match kind {
                0 => a,
                1 => !0,
                2 => a & u128::from_le_bytes([0x80; 16]),
                _ => 0,
            };
            let keep = u128::from(next()) | u128::from(next()) << 64;
            let mut lanes = 0u128;
            for lane in 0..128 / bits {
                if keep >> lane & 1 != 0 {
                    lanes |= ((1u128 << bits) - 1) << (lane * bits);
                }
            }
            let b = u128::from(next()) | u128::from(next()) << 64;
            (a, (a & lanes) | (b & !lanes))
        };
        // (word without size, Q and registers, operation, sizes, container
        // of a REV, reads Rm, compares with zero).
        let forms: [(u32, LaneOp, u32, u16, bool, bool); 8] = [
            (0x0e20_8400, LaneOp::Add, 4, 0, true, false),
            (0x2e20_8400, LaneOp::Sub, 4, 0, true, false),
            (0x2e20_8c00, LaneOp::CmEq, 4, 0, true, false),
            (0x0e20_8c00, LaneOp::CmTst, 4, 0, true, false),
            (0x0e20_9800, LaneOp::CmEq, 4, 0, false, true),
            (0x0e20_0800, LaneOp::Rev, 3, 64, false, false),
            (0x2e20_0800, LaneOp::Rev, 2, 32, false, false),
            (0x0e20_1800, LaneOp::Rev, 1, 16, false, false),
        ];
        let mut cases = Vec::new();
        for (base, op, sizes, container, reads_m, zero) in forms {
            for size in 0..sizes {
                for q in [false, true] {
                    if size == 3 && !q {
                        continue;
                    }
                    let lanes = (if q { 128 } else { 64 }) / (8u32 << size);
                    // The forms of two registers have no Rm.
                    let rm = if reads_m { 2 << 16 } else { 0 };
                    let word = base | u32::from(q) << 30 | size << 22 | rm | 1 << 5;
                    let code = Lanes::new(op, size as u8, lanes as u8).imm(container);
                    cases.push((word, code, reads_m, zero));
                }
            }
        }
        // ADD and SUB of the scalar D registers.
        for (word, op) in [(0x5ee0_8400, LaneOp::Add), (0x7ee0_8400, LaneOp::Sub)] {
            cases.push((word | 2 << 16 | 1 << 5, Lanes::new(op, 3, 1), true, false));
        }
        for (word, code, reads_m, zero) in cases {
            for round in 0..64 {
                let (n, m) = vector(8 << code.size);
                let m = if reads_m { m } else { 0 };
                let expected = eval(code, n, m, 0, 0).0;
                for jit in [false, true] {
                    // The instruction, then `b .`.
                    let mut cpu = cpu(&[word, 0x1400_0000]);
                    cpu.state.enable_fp();
                    cpu.set_jit(jit).unwrap();
                    cpu.state.set_v(0, u128::MAX);
                    cpu.state.set_v(1, n);
                    cpu.state.set_v(2, m);
                    assert_eq!(cpu.run(2), Stop::Budget);
                    assert_eq!(
                        cpu.state.v(0),
                        expected,
                        "{word:#010x} {code:?} zero {zero} jit {jit} round {round}: {n:#x} {m:#x}"
                    );
                    if jit {
                        assert_eq!(cpu.jit_counts().interpreted_instructions, 0);
                    }
                }
            }
        }
        // The crypto operations: `SHA256H q0, q1, v2.4s` and the others of
        // the 3d set, through their own helpers.
        let crypto_words: [(u32, Crypto); 14] = [
            (0x4e28_4820, Crypto::AesE),
            (0x4e28_5820, Crypto::AesD),
            (0x4e28_6820, Crypto::AesMc),
            (0x4e28_7820, Crypto::AesImc),
            (0x5e02_0020, Crypto::Sha1C),
            (0x5e02_1020, Crypto::Sha1P),
            (0x5e02_2020, Crypto::Sha1M),
            (0x5e28_0820, Crypto::Sha1H),
            (0x5e02_3020, Crypto::Sha1Su0),
            (0x5e28_1820, Crypto::Sha1Su1),
            (0x5e02_4020, Crypto::Sha256H),
            (0x5e02_5020, Crypto::Sha256H2),
            (0x5e28_2820, Crypto::Sha256Su0),
            (0x5e02_6020, Crypto::Sha256Su1),
        ];
        for (word, operation) in crypto_words {
            let record = crate::generated::decode::decode(word)
                .expect("a crypto record")
                .record;
            let (planned, plan_d, plan_m) =
                crate::lift::crypto::plan(record).expect("a crypto plan");
            assert_eq!(planned, operation, "{word:#010x}");
            for _ in 0..16 {
                let (d, n) = vector(32);
                let (m, _) = vector(32);
                let expected = crypto(
                    operation,
                    if plan_d { d } else { 0 },
                    n,
                    if plan_m { m } else { 0 },
                );
                for jit in [false, true] {
                    let mut cpu = cpu(&[word, 0x1400_0000]);
                    cpu.state.enable_fp();
                    cpu.set_jit(jit).unwrap();
                    cpu.state.set_v(0, d);
                    cpu.state.set_v(1, n);
                    cpu.state.set_v(2, m);
                    assert_eq!(cpu.run(2), Stop::Budget);
                    assert_eq!(cpu.state.v(0), expected, "{operation:?} jit {jit}");
                }
            }
        }
    }

    /// Card J10: three blocks a multiple of `JUMP_SETS` instructions apart
    /// take the same set of the jump cache, which has two entries, so that each
    /// exit misses it. The thunk serves the miss with the code of the next
    /// block, and the run does not come back to the loop for it. The registers
    /// are those of the interpreter, and of a run that comes back for every
    /// miss.
    #[test]
    fn a_miss_of_the_jump_cache_is_served_without_a_return_to_the_loop() {
        const APART: usize = 4 * jit::JUMP_SETS;
        const OTHER: u64 = BASE + APART as u64;
        // Far enough for a place of its own in the cache of blocks.
        const FAR: usize = 4 << 20;
        const _: () = assert!(FAR.is_multiple_of(APART));
        const THIRD: u64 = BASE + FAR as u64;
        const _: () = assert!(jit::JUMP_WAYS == 2);
        assert_eq!(jit::jump_index(BASE, 0), jit::jump_index(OTHER, 0));
        let make = |jit: bool, serve: bool| {
            let mut data = vec![0u8; FAR + 0x1000];
            // add x0, x0, #1 ; br x2 / add x1, x1, #1 ; br x4 / the same ; br x3
            for (at, words) in [
                (0usize, [0x9100_0400u32, 0xd61f_0040]),
                (APART, [0x9100_0421, 0xd61f_0080]),
                (FAR, [0x9100_0421, 0xd61f_0060]),
            ] {
                for (n, word) in words.iter().enumerate() {
                    data[at + n * 4..at + n * 4 + 4].copy_from_slice(&word.to_le_bytes());
                }
            }
            let mut cpu = Cpu::new(FlatMemory::new(BASE, data), State::reset(BASE));
            cpu.state.set_x(2, OTHER);
            cpu.state.set_x(3, BASE);
            cpu.state.set_x(4, THIRD);
            if jit {
                cpu.set_jit(true).unwrap();
                cpu.set_chaining(true).unwrap();
                cpu.chaining.serve = serve;
            }
            cpu
        };
        let mut interpreted = make(false, false);
        let mut served = make(true, true);
        let mut returned = make(true, false);
        for cpu in [&mut interpreted, &mut served, &mut returned] {
            assert_eq!(cpu.run(4000), Stop::Budget);
        }
        for cpu in [&served, &returned] {
            assert_eq!(
                (
                    cpu.state.x(0),
                    cpu.state.x(1),
                    cpu.state.pc(),
                    cpu.instructions
                ),
                (
                    interpreted.state.x(0),
                    interpreted.state.x(1),
                    interpreted.state.pc(),
                    interpreted.instructions
                )
            );
        }
        assert_eq!(interpreted.state.x(0) + interpreted.state.x(1), 2000);
        let (served, returned) = (served.jit_counts(), returned.jit_counts());
        // Without the thunk every exit after the first ones misses and
        // comes back; with it only the first ones do.
        assert_eq!(returned.jump_served, 0);
        assert!(returned.lookups > 1900, "{returned:?}");
        assert!(served.lookups <= 4, "{served:?}");
        assert!(served.jump_served > 1900, "{served:?}");
        assert!(served.compiled_runs <= 8, "{served:?}");
    }

    #[test]
    fn a_counted_loop_runs_to_its_end_with_the_flags_of_the_last_compare() {
        let mut cpu = cpu(&LOOP);
        cpu.state.set_x(1, 1000);
        assert_eq!(cpu.run(3000), Stop::Budget);
        assert_eq!(cpu.taken, None);
        assert_eq!(cpu.state.x(0), 1000);
        assert_eq!(cpu.state.x(1), 0);
        assert_eq!(cpu.state.pc(), BASE + 12);
        // 1 - 1: zero, and no borrow, so Z and C.
        assert_eq!(cpu.state.nzcv(), 0b0110);
        assert_eq!(cpu.instructions, 3000);
        // One block of three instructions, translated once.
        assert_eq!(cpu.translations, 1);
    }

    #[test]
    fn block_counts_measure_rollback_work_and_pairs_without_changing_execution() {
        // add x4, x4, #1 ; ldp x0, x1, [x2] ; stp x0, x1, [x3] ;
        // movz x4, #0 ; b .
        let words = [
            0x9100_0484,
            0xa940_0440,
            0xa900_0460,
            0xd280_0004,
            0x1400_0000,
        ];
        let mut plain = cpu(&words);
        let mut counted = cpu(&words);
        counted.block_counts = Some(BlockCounts::default());
        for cpu in [&mut plain, &mut counted] {
            cpu.state.set_x(2, BASE + 0x1000);
            cpu.state.set_x(3, BASE + 0x1010);
            cpu.memory.write(BASE + 0x1000, &[0x5a; 16]).unwrap();
            let (completed, halt) = cpu.run_block(false).unwrap();
            assert_eq!(completed, 5);
            assert!(halt.is_none());
            let mut copied = [0; 16];
            cpu.memory.read(BASE + 0x1010, &mut copied).unwrap();
            assert_eq!(copied, [0x5a; 16]);
        }
        assert_eq!(counted.state.slots, plain.state.slots);
        let counts = counted.block_counts.unwrap();
        assert_eq!(counts.blocks, 1);
        assert_eq!((counts.ldp_x, counts.stp_x), (1, 1));
        assert_eq!(counts.alignment_operations, 6);
        // The discarded add restores X4, on the cold path of the exits
        // only: no operation of the block serves an exit (card S4). The
        // fault PC of an access is no operation: the exit carries its
        // distance from the entry (#1143).
        assert_eq!(counts.exit_writeback_operations, 0);
    }

    #[test]
    fn a_machine_cpu_leaves_its_loop_when_its_timer_is_due() {
        // Count four instructions per tick so the deadline cannot pass
        // while the host has descheduled the test.
        let budget = 30_000_000;
        let deadline = 200_000;
        let run = |machine: bool| {
            let mut cpu = cpu(&LOOP);
            cpu.state.set_x(1, budget);
            cpu.instructions_per_tick = Some(4);
            let timer = &mut cpu.state.system.timers[1];
            timer.compare = deadline;
            timer.set_control(1);
            if machine {
                cpu.lines = Some(std::sync::Arc::new(Lines::default()));
            }
            assert_eq!(cpu.run(budget), Stop::Budget);
            cpu.instructions
        };
        let ran = run(true);
        assert!((4 * deadline..budget / 10).contains(&ran), "{ran}");
        assert_eq!(run(false), budget);
    }

    #[test]
    fn a_replaced_state_runs_on_caches_that_are_built_again() {
        let mut cpu = cpu(&LOOP);
        cpu.state.set_x(1, 1000);
        assert_eq!(cpu.run(300), Stop::Budget);
        assert!(
            cpu.blocks.entries.iter().any(Option::is_some)
                || cpu.singles.entries.iter().any(Option::is_some)
        );
        let translations = cpu.translations;
        let mut state = State::reset(BASE);
        state.set_x(1, 5);
        cpu.replace_state(state);
        // No block and no translation of the state before is kept.
        assert_eq!(cpu.tlb_entries(), 0);
        assert!(cpu.blocks.entries.iter().all(Option::is_none));
        assert!(cpu.singles.entries.iter().all(Option::is_none));
        assert_eq!(cpu.state.x(0), 0);
        assert_eq!(cpu.run(15), Stop::Budget);
        assert_eq!(cpu.state.x(0), 5);
        assert!(cpu.translations > translations);
    }

    /// A block with no code, for a test of the store.
    fn stored(phys: u64) -> BlockBox {
        let source = Source {
            phys,
            context: State::reset(BASE).context,
            features: crate::Features::SET_3D,
            flags: 0,
        };
        BlockBox::new(&Body::default(), source, None).unwrap()
    }

    /// Card #2923: a CPU that freed a whole generation of the store at once
    /// answered the broadcasts of the others 50 to 100 ms late, and macOS
    /// panicked on a spinlock.
    #[test]
    fn a_dropped_generation_is_freed_a_few_blocks_at_a_time() {
        const BLOCKS: usize = 1000;
        let mut cache = Cache::new();
        cache.spare_bytes = BLOCKS * stored(0).heap_bytes();
        let context = State::reset(BASE).context;
        let left = |cache: &Cache| cache.retired.as_ref().map_or(0, |retired| retired.len());
        let mut turns = 0;
        for n in 0..BLOCKS * 6 {
            let (old, before) = (cache.old.len(), left(&cache));
            let turned = cache.young.len() == BLOCKS;
            cache.keep(stored(n as u64 * 4));
            assert!(cache.replaced.is_empty());
            cache.left.clear();
            if turned {
                // The generation before is gone, and this one is not freed
                // at once.
                assert_eq!(before, 0, "block {n}");
                assert_eq!(left(&cache), old.saturating_sub(2), "block {n}");
                assert!(std::mem::take(&mut cache.turned), "block {n}");
                turns += 1;
            } else {
                assert!(before - left(&cache) <= 2, "block {n}");
                assert!(!cache.turned);
            }
        }
        assert_eq!(turns, 5);
        // A block of a retired generation does not come back.
        assert!(!cache.revive(0, 0, context));
        assert!(cache.revive(0, (BLOCKS as u64 * 6 - 1) * 4, context));
    }

    /// Card #2967: a block is freed a while after the turn that dropped it,
    /// and links to it can last until then. For each reason that drops a
    /// block, no link leads to one that is freed, and no entry of the jump
    /// cache to one that a turn dropped.
    #[test]
    fn compiled_code_never_leads_to_a_block_that_was_dropped() {
        /// Places whose blocks take the same entries of the cache.
        const PLACES: u64 = 8;
        const STRIDE: u64 = 4 * CACHE_ENTRIES as u64;
        /// Blocks of `add x0, x0, #1 ; b .+4`, more than one look of the
        /// loop unlinks, and at the end `br x2`, to the first.
        const CHAIN: u64 = 100;
        /// Two passes over the blocks of a place.
        const PASSES: u64 = 2 * (2 * CHAIN + 1);
        let mut data = vec![0u8; (PLACES * STRIDE) as usize];
        for place in 0..PLACES {
            for n in 0..=2 * CHAIN {
                let word: u32 = match n {
                    n if n == 2 * CHAIN => 0xd61f_0040,
                    n if n % 2 == 0 => 0x9100_0400,
                    _ => 0x1400_0001,
                };
                let at = (place * STRIDE + 4 * n) as usize;
                data[at..at + 4].copy_from_slice(&word.to_le_bytes());
            }
        }
        let mut cpu = Cpu::new(FlatMemory::new(BASE, data), State::reset(BASE));
        cpu.set_jit(true).unwrap();
        cpu.set_chaining(true).unwrap();
        cpu.set_superblocks(false);
        fn code<'a>(blocks: impl Iterator<Item = &'a BlockBox>) -> FastSet<u64> {
            blocks
                .filter_map(|block| Some(block.code?.address))
                .collect()
        }
        let dangling = |cpu: &mut Cpu<FlatMemory>| {
            // What the next lookup of the loop does first.
            cpu.unlink_dropped();
            let cache = &cpu.blocks;
            let jit = cpu.jit.as_ref().unwrap();
            let entries = cache.entries.iter().flatten();
            let found = code(
                entries
                    .chain(cache.young.values())
                    .chain(cache.old.values()),
            );
            let links = jit.link_targets().filter(|at| !found.contains(at));
            let jumps = jit.jump_targets().filter(|at| !found.contains(at));
            (links.count(), jumps.count())
        };
        let (mut sum, mut turns) = (0, 0);
        // Whether the visit unlinked a turn or a replaced block.
        let mut visit = |cpu: &mut Cpu<FlatMemory>, place: u64| {
            let start = BASE + place * STRIDE;
            cpu.state.set_pc(start);
            cpu.state.set_x(2, start);
            let before = cpu.jit_counts().unlinks_dropped;
            assert_eq!(cpu.run(PASSES), Stop::Budget);
            sum += 2 * CHAIN;
            assert_eq!(cpu.state.x(0), sum, "place {place}");
            let dropped = cpu.jit_counts().unlinks_dropped > before;
            let retired = cpu
                .blocks
                .retired
                .as_ref()
                .map_or(0, ExactSizeIterator::len);
            let (links, jumps) = dangling(cpu);
            assert_eq!(jumps, 0, "place {place}");
            // A link that leads to no block that a lookup finds leads to one
            // of the retired generation, which are whole.
            assert!(links <= 2 * retired, "{links} links, {retired} blocks");
            dropped
        };
        visit(&mut cpu, 0);
        cpu.blocks.spare_bytes = 5 * cpu
            .blocks
            .entries
            .iter()
            .flatten()
            .map(|block| block.heap_bytes())
            .sum::<usize>()
            / 2;
        for step in 1..200u64 {
            // The place 0 runs in every window, and the others in turn.
            let place = if step % 2 == 0 {
                0
            } else {
                1 + step / 2 % (PLACES - 1)
            };
            if step % 37 == 0 {
                // Other bytes, whose blocks take the place of those before.
                let word: u32 = if step % 2 == 0 {
                    0x1400_0001
                } else {
                    0xd503_201f
                };
                cpu.memory
                    .write(BASE + place * STRIDE + 4, &word.to_le_bytes())
                    .unwrap();
            }
            turns += u32::from(visit(&mut cpu, place));
        }
        assert!(turns > 10, "{turns} turns");
        // The blocks that compiled code just chained leave at once, for each
        // of the two reasons: a turn dropped them, or others took their
        // places. Their links are more than `UNLINKS`.
        for turned in [true, false] {
            visit(&mut cpu, 0);
            visit(&mut cpu, 0);
            let links = cpu.jit_links();
            assert!(links > UNLINKS + 16, "{links}");
            assert!(cpu.jit.as_ref().unwrap().jump_targets().count() > 0);
            let cache = &mut cpu.blocks;
            let gone = cache.entries.iter_mut().filter_map(Option::take);
            if turned {
                cache.left.extend(gone);
                cache.turned = true;
            } else {
                cache.replaced.extend(gone);
            }
            assert_eq!(dangling(&mut cpu), (0, 0), "turned {turned}");
        }
        // A reset drops every block.
        cpu.replace_state(State::reset(BASE));
        assert_eq!((cpu.jit_links(), dangling(&mut cpu)), (0, (0, 0)));
    }

    /// The code of the tests of an exit by a fault: a constant and a sum
    /// that only the exit needs in a register, and a load of `x1`.
    const FAULTS: [u32; 6] = [
        0xd280_00e2, // movz x2, #7
        0x9100_0400, // add x0, x0, #1
        0x8b02_0004, // add x4, x0, x2
        0xf940_0023, // ldr x3, [x1]
        0x9100_04a5, // add x5, x5, #1
        HVC_0,
    ];

    /// A CPU that ran `FAULTS` once with no fault, and then a block at
    /// another place, so that the block of `FAULTS` is not the one that was
    /// lifted last. Its vector table is `HVC`.
    fn cpu_past_faults(jit: bool) -> Cpu<FlatMemory> {
        let mut cpu = cpu(&FAULTS);
        for at in [BASE + 0x800, BASE + 0x1200] {
            cpu.memory.write(at, &HVC_0.to_le_bytes()).unwrap();
        }
        cpu.set_jit(jit).unwrap();
        cpu.state.system.regs[reg::VBAR_EL1] = BASE + 0x1000;
        cpu.state.set_x(1, BASE + 0x1800);
        cpu.state.set_x(0, 1);
        assert!(matches!(cpu.run(1000), Stop::Hypercall { .. }));
        assert_eq!([0, 2, 4, 5].map(|n| cpu.state.x(n)), [2, 7, 9, 1]);
        cpu.state.set_pc(BASE + 0x800);
        assert!(matches!(cpu.run(1000), Stop::Hypercall { .. }));
        cpu.state.set_pc(BASE);
        cpu.state.set_x(0, 100);
        // Below the RAM: an external abort.
        cpu.state.set_x(1, 0);
        cpu
    }

    /// Card #3125, the first point of failure: the code in the memory of
    /// the guest changes between the compile and the fault, as by a store
    /// of another CPU whose code mail is not here yet. The registers after
    /// the fault are those of the code that ran, not of the bytes that are
    /// in memory by then.
    #[test]
    fn a_fault_after_the_code_changed_leaves_the_registers_of_the_code_that_ran() {
        for jit in [false, true] {
            let mut cpu = cpu_past_faults(jit);
            let host = cpu.memory.host_page(BASE).unwrap().base as *mut u32;
            // movz x2, #9 ; add x0, x0, #2 ; add x4, x0, x0 ; nop, with no
            // word to the memory of a write.
            let other = [0xd280_0122u32, 0x9100_0800, 0x8b00_0004, 0xd503_201f];
            for (n, word) in other.iter().enumerate() {
                // SAFETY: the page of the memory of the test, which nothing
                // else uses now.
                unsafe { host.add(n).write_volatile(word.to_le()) };
            }
            let before = (cpu.translations, cpu.jit_counts().lifted_again);
            assert!(matches!(cpu.run(1000), Stop::Hypercall { .. }));
            let taken = cpu.taken.unwrap();
            assert!(matches!(
                taken.cause,
                Cause::Exception(Exception::DataAbort { .. })
            ));
            assert_eq!(taken.from, BASE + 12, "jit {jit}");
            assert_eq!(
                [0, 2, 3, 4, 5].map(|n| cpu.state.x(n)),
                [101, 7, 0, 108, 1],
                "jit {jit}"
            );
            // The block of the vector is new, and the other one was lifted
            // again for its exit, where the JIT is on.
            let after = (cpu.translations, cpu.jit_counts().lifted_again);
            assert_eq!(after, (before.0 + 1, before.1 + u64::from(jit)));
            // The memory hears of the write now: the new code runs.
            let bytes = other.map(u32::to_le_bytes).concat();
            cpu.memory.write(BASE, &bytes).unwrap();
            cpu.state.set_pc(BASE);
            assert!(matches!(cpu.run(1000), Stop::Hypercall { .. }));
            assert_eq!(
                [0, 2, 3, 4, 5].map(|n| cpu.state.x(n)),
                [103, 9, 0, 206, 2],
                "jit {jit}"
            );
        }
    }

    /// Card #3125: a block that leaves by a fault again is not lifted for
    /// each exit, also when other blocks were lifted between, and another
    /// block at its address does not take its place.
    #[test]
    fn a_block_that_faults_again_is_lifted_once() {
        let mut cpu = cpu_past_faults(true);
        for (round, wrote) in [(0, 101), (1, 201)] {
            cpu.state.set_pc(BASE);
            cpu.state.set_x(0, wrote - 1);
            cpu.state.set_x(1, 0);
            assert!(matches!(cpu.run(1000), Stop::Hypercall { .. }));
            assert_eq!([0, 2, 4].map(|n| cpu.state.x(n)), [wrote, 7, wrote + 7]);
            assert_eq!(cpu.jit_counts().lifted_again, 1, "round {round}");
            // A block that was not lifted yet.
            let at = BASE + 0x900 + round * 0x40;
            cpu.memory.write(at, &HVC_0.to_le_bytes()).unwrap();
            cpu.state.set_pc(at);
            assert!(matches!(cpu.run(1000), Stop::Hypercall { .. }));
        }
        // movz x2, #9 in place of #7, and a run without a fault, which
        // translates the block, before the one with the fault.
        cpu.memory
            .write(BASE, &0xd280_0122u32.to_le_bytes())
            .unwrap();
        for address in [BASE + 0x1800, 0] {
            cpu.state.set_pc(BASE);
            cpu.state.set_x(0, 300);
            cpu.state.set_x(1, address);
            assert!(matches!(cpu.run(1000), Stop::Hypercall { .. }));
            assert_eq!([0, 2, 4].map(|n| cpu.state.x(n)), [301, 9, 310]);
        }
    }

    /// Card #3125, for the code cache that all CPUs will share (card #3124,
    /// B1): the compiled code of one record runs on two threads at the same
    /// time, each with the frame, the registers and the memory of a CPU of
    /// its own. The block takes words through its frame to helper calls,
    /// and every fourth run leaves by a fault, which lifts it again.
    #[test]
    fn two_cpus_run_one_record_with_their_own_frames() {
        // ldp x6, x7, [x1] ; mul x10, x6, x0 ; add x6, x6, x7 ;
        // stp x6, x10, [x1, #16] ; subs x4, x6, #5 ; csel x5, x6, x7, lt ;
        // udiv x9, x6, x0 ; crc32x w11, w0, x6 ; movz x2, #7 ;
        // add x12, x0, x2 ; ldr x3, [x8] ; add x13, x9, x3 ; hvc.
        let words = [
            0xa940_1c26,
            0x9b00_7cca,
            0x8b07_00c6,
            0xa901_2826,
            0xf100_14c4,
            0x9a87_b0c5,
            0x9ac0_08c9,
            0x9ac6_4c0b,
            0xd280_00e2,
            0x8b02_000c,
            0xf940_0103,
            0x8b03_012d,
            HVC_0,
        ];
        const REGISTERS: [usize; 12] = [2, 3, 4, 5, 6, 7, 9, 10, 11, 12, 13, 0];
        /// What the threads share.
        struct Shared<'a>(&'a jit::Jit, *mut Compiled);
        // SAFETY: the threads only read the record and the JIT: the block
        // has no link and no lookup, and none is compiled while they run.
        unsafe impl Sync for Shared<'_> {}
        // The state at the entry of the run `round` of the CPU `id`.
        let enter = |cpu: &mut Cpu<FlatMemory>, id: u64, round: u64| {
            for register in REGISTERS {
                cpu.state.set_x(register, 0);
            }
            let value = (id << 40 | round).wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
            let bytes = [value.to_le_bytes(), (value ^ id).to_le_bytes()].concat();
            cpu.memory.write(BASE + 0x1000, &bytes).unwrap();
            cpu.state.set_x(0, value >> 32 | 1);
            cpu.state.set_x(1, BASE + 0x1000);
            // Every fourth run loads from below the RAM.
            let address = if round % 4 == 3 { 0 } else { BASE + 0x1010 };
            cpu.state.set_x(8, address);
            cpu.state.set_pc(BASE);
        };
        let left = |cpu: &mut Cpu<FlatMemory>| {
            let mut stored = [0u8; 16];
            cpu.memory.read(BASE + 0x1010, &mut stored).unwrap();
            (REGISTERS.map(|n| cpu.state.x(n)), stored)
        };
        let mut owner = cpu(&words);
        owner.set_jit(true).unwrap();
        enter(&mut owner, 0, 0);
        assert!(matches!(owner.run(1000), Stop::Hypercall { .. }));
        let index = Cache::index(BASE);
        let record: *mut Compiled = &mut **owner.blocks.entries[index].as_mut().unwrap();
        let shared = Shared(owner.jit.as_ref().unwrap(), record);
        let start = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for id in [1, 2] {
                let (shared, start) = (&shared, &start);
                scope.spawn(move || {
                    let mut own = cpu(&words);
                    own.set_jit(true).unwrap();
                    // The interpreter says what each run leaves.
                    let mut other = cpu(&words);
                    other.set_jit(false).unwrap();
                    // For the features of its lifter.
                    enter(&mut own, id, 0);
                    assert!(matches!(own.run(1000), Stop::Hypercall { .. }));
                    start.wait();
                    for round in 0..4000 {
                        enter(&mut own, id, round);
                        enter(&mut other, id, round);
                        // SAFETY: the record is alive, and its code is
                        // current while the threads run (`Shared`).
                        let ran = unsafe {
                            let entry = (*shared.1).code.unwrap();
                            run_chained(
                                shared.1,
                                &entry,
                                shared.0,
                                &mut own.translator,
                                &mut own.state,
                                &mut own.memory,
                                &mut own.side,
                                1000,
                                &mut own.jit_counts,
                                None,
                                None,
                                None,
                            )
                        }
                        .unwrap();
                        let faulted = round % 4 == 3;
                        assert_eq!(ran.halt.is_some(), faulted, "{id} {round}");
                        assert_eq!(ran.count, if faulted { 10 } else { 13 });
                        let _ = other.run(ran.count.into());
                        assert_eq!(left(&mut own), left(&mut other), "{id} {round}");
                    }
                    assert_ne!(own.translator.run_frame[..64], [0; 64]);
                });
            }
        });
    }

    /// Card #3125: a block lifted again that is not the block that was
    /// compiled stops the CPU before it writes a register.
    #[test]
    fn a_block_that_lifts_to_another_block_stops_the_cpu() {
        let mut cpu = cpu_past_faults(true);
        let index = Cache::index(BASE);
        // As if the record had forgotten how the block was lifted.
        cpu.blocks.entries[index].as_mut().unwrap().flags |= flag::SINGLE;
        let stop = cpu.run(1000);
        assert!(
            matches!(&stop, Stop::Host(message) if message.contains("lifted again")
                && message.contains("instructions 6 then, 1 now")
                && message.contains("exits not the same")),
            "{stop:?}"
        );
        assert_eq!([0, 2, 3, 4, 5].map(|n| cpu.state.x(n)), [100, 7, 0, 9, 1]);
    }

    /// Card #3125: a record takes under a third of the bytes of the block
    /// with all of its operations, and it is one allocation.
    #[test]
    fn a_record_is_a_third_of_its_block_at_most() {
        // A load and a store of a pair, a flag, a select and a helper call:
        // ldp x6, x7, [x1] ; add x6, x6, x7 ; stp x6, x7, [x1, #16] ;
        // subs x4, x6, #5 ; csel x5, x6, x7, lt ; ldrb w8, [x1, #1] ;
        // udiv x9, x6, x7 ; str x9, [x1, #32] ; hvc.
        let mut cpu = cpu(&[
            0xa940_1c26,
            0x8b07_00c6,
            0xa901_1c26,
            0xf100_14c4,
            0x9a87_b0c5,
            0x3940_0428,
            0x9ac7_08c9,
            0xf900_1029,
            HVC_0,
        ]);
        cpu.set_jit(true).unwrap();
        cpu.state.set_x(1, BASE + 0x1000);
        assert!(matches!(cpu.run(1000), Stop::Hypercall { .. }));
        let record = cpu.blocks.entries[Cache::index(BASE)].as_ref().unwrap();
        cpu.translator.lift_again(record).unwrap();
        let bytes = record.heap_bytes();
        let whole = cpu.translator.lifted.keep().heap_bytes();
        eprintln!("{bytes} bytes, {whole} with every operation");
        assert!(bytes * 3 < whole, "{bytes} of {whole}");
    }

    /// Card #3125: the count of the records is that of the blocks that got
    /// code, each once, with the bytes that the store counts for them.
    #[test]
    fn the_records_of_the_compiled_blocks_are_counted_once() {
        let mut cpu = cpu(&LOOP);
        cpu.set_jit(true).unwrap();
        cpu.state.set_x(1, 1000);
        assert_eq!(cpu.run(300), Stop::Budget);
        let held = |cpu: &Cpu<FlatMemory>| {
            let blocks = [&cpu.blocks, &cpu.singles];
            let held = blocks
                .iter()
                .flat_map(|cache| cache.entries.iter().flatten());
            held.fold((0, 0), |(count, bytes), block| {
                (count + 1, bytes + block.heap_bytes() as u64)
            })
        };
        let counts = cpu.jit_counts();
        assert!(counts.records > 0);
        assert_eq!((counts.records, counts.record_bytes), held(&cpu));
        assert_eq!(cpu.run(300), Stop::Budget);
        assert_eq!(cpu.jit_counts().records, counts.records);
    }

    /// `FlatMemory` that names the pages whose code a write ended, as the
    /// memory of a machine does (macos-m1 card #3131).
    struct Named {
        flat: FlatMemory,
        /// The pages that hold code, and those that a write ended, in order.
        code: std::collections::BTreeSet<u64>,
        ended: Vec<u64>,
        /// Once, after the word at the first address is read: another CPU
        /// writes the word at the second.
        strike: Option<(u64, u64, u32)>,
    }

    impl Named {
        fn new(data: Vec<u8>) -> Self {
            Self {
                flat: FlatMemory::new(BASE, data),
                code: Default::default(),
                ended: Vec::new(),
                strike: None,
            }
        }

        fn ends(&mut self, address: u64) {
            if self.code.remove(&(address & !0xfff)) {
                self.ended.push(address & !0xfff);
            }
        }
    }

    impl Memory for Named {
        fn read(&mut self, address: u64, bytes: &mut [u8]) -> vmlab_hv_tcg::Result<()> {
            self.flat.read(address, bytes)?;
            if let Some((_, to, word)) = self.strike.take_if(|strike| strike.0 == address) {
                self.write(to, &word.to_le_bytes())?;
            }
            Ok(())
        }
        fn write(&mut self, address: u64, bytes: &[u8]) -> vmlab_hv_tcg::Result<()> {
            self.flat.write(address, bytes)?;
            self.ends(address);
            Ok(())
        }
        fn generation(&self) -> u64 {
            self.flat.generation()
        }
        fn code_stamp(&self, address: u64, len: usize) -> Option<CodeStamp> {
            self.flat.code_stamp(address, len)
        }
        fn ram_bounds(&self, address: u64) -> Option<(u64, u64)> {
            self.flat.ram_bounds(address)
        }
        fn load_reserved(&mut self, address: u64, bytes: &mut [u8]) -> vmlab_hv_tcg::Result<u64> {
            self.flat.load_reserved(address, bytes)
        }
        fn store_conditional(
            &mut self,
            address: u64,
            bytes: &[u8],
            generation: u64,
        ) -> vmlab_hv_tcg::Result<bool> {
            let wrote = self.flat.store_conditional(address, bytes, generation)?;
            if wrote {
                self.ends(address);
            }
            Ok(wrote)
        }
        fn transaction_lock(&self) -> Option<std::sync::Arc<parking_lot::ReentrantMutex<()>>> {
            self.flat.transaction_lock()
        }
        fn watch_code(&mut self, address: u64) -> Option<u32> {
            self.code.insert(address & !0xfff);
            self.flat.watch_code(address)
        }
        fn watch_holds(&self, address: u64, word: u32) -> bool {
            self.flat.watch_holds(address, word)
        }
        fn code_ends(&self) -> Option<u64> {
            Some(self.ended.len() as u64)
        }
        fn code_ended_since(&self, count: u64, pages: &mut Vec<u64>) -> Option<u64> {
            pages.extend(&self.ended[count as usize..]);
            self.code_ends()
        }
        fn holds_code(&self, address: u64) -> Option<bool> {
            Some(self.code.contains(&(address & !0xfff)))
        }
    }

    /// macos-m1 card #3131, I1: a write into a page ends each of its blocks,
    /// in the entries, in the store, and where a block waits to be freed. No
    /// link leads to one of them, and every link of another page stays.
    #[test]
    fn a_write_into_code_ends_the_blocks_of_its_page_wherever_they_are() {
        /// `add x0, x0, #1 ; b .+4`, and at the end `br x2`, to the first.
        const CHAIN: u64 = 100;
        const PASSES: u64 = 2 * (2 * CHAIN + 1);
        let mut data = vec![0u8; 0x3000];
        for page in 0..3 {
            for n in 0..=2 * CHAIN {
                let word: u32 = match n {
                    n if n == 2 * CHAIN => 0xd61f_0040,
                    n if n % 2 == 0 => 0x9100_0400,
                    _ => 0x1400_0001,
                };
                let at = (page * 0x1000 + 4 * n) as usize;
                data[at..at + 4].copy_from_slice(&word.to_le_bytes());
            }
        }
        for place in ["entries", "young", "old", "retired", "left", "replaced"] {
            let mut cpu = Cpu::new(Named::new(data.clone()), State::reset(BASE));
            cpu.set_jit(true).unwrap();
            cpu.set_chaining(true).unwrap();
            cpu.set_superblocks(false);
            cpu.set_code_pages(true);
            let run = |cpu: &mut Cpu<Named>, page: u64| {
                let start = BASE + page * 0x1000;
                cpu.state.set_pc(start);
                cpu.state.set_x(0, 0);
                cpu.state.set_x(2, start);
                assert_eq!(cpu.run(PASSES), Stop::Budget);
                cpu.state.x(0)
            };
            let links = |cpu: &Cpu<Named>, page: u64| {
                let blocks = &cpu.blocks.pages[&((BASE >> 12) + page)];
                let code: FastSet<u64> = blocks
                    .iter()
                    // SAFETY: the blocks of the list live.
                    .filter_map(|at| unsafe { (*(*at as *const Compiled)).code })
                    .map(|code| code.address)
                    .collect();
                let jit = cpu.jit.as_ref().unwrap();
                jit.link_targets().filter(|at| code.contains(at)).count()
            };
            for page in [0, 1, 0, 1] {
                assert_eq!(run(&mut cpu, page), 2 * CHAIN, "{place}");
            }
            let (gone, kept) = (links(&cpu, 0), links(&cpu, 1));
            assert!(gone as u64 >= CHAIN - 1, "{place}: {gone} links");
            assert_eq!(cpu.jit_links(), gone + kept, "{place}");
            // Move the blocks of page 0 to the place.
            let cache = &mut cpu.blocks;
            let blocks: Vec<_> = cache
                .entries
                .iter_mut()
                .filter_map(|entry| entry.take_if(|block| block.phys >> 12 == BASE >> 12))
                .collect();
            assert!(blocks.len() as u64 > CHAIN, "{place}");
            let count = blocks.len() as u64;
            let mut store = SplitMap::default();
            match place {
                "entries" => {
                    for block in blocks {
                        let index = Cache::index(block.phys);
                        cache.entries[index] = Some(block);
                    }
                }
                "left" => cache.left = blocks,
                "replaced" => cache.replaced = blocks,
                _ => {
                    for block in blocks {
                        store.insert((block.phys, block.context), block);
                    }
                    match place {
                        "young" => cache.young = store,
                        "old" => cache.old = store,
                        _ => cache.retired = Some(store.into_iter()),
                    }
                }
            }
            let before = cpu.jit_counts();
            // Another CPU makes the first `add` one of two.
            cpu.memory
                .write(BASE, &0x9100_0800_u32.to_le_bytes())
                .unwrap();
            cpu.settle();
            let after = cpu.jit_counts();
            assert_eq!(after.blocks_ended - before.blocks_ended, count, "{place}");
            assert_eq!(after.pages_ended - before.pages_ended, 1, "{place}");
            let cut = after.code_unlinks - before.code_unlinks;
            assert_eq!(cut, gone as u64, "{place}");
            assert_eq!(after.epochs_whole, before.epochs_whole, "{place}");
            assert_eq!(cpu.jit_links(), kept, "{place}");
            assert_eq!(links(&cpu, 1), kept, "{place}");
            assert_eq!(cpu.jit.as_ref().unwrap().jump_targets().count(), 0);
            assert!(!cpu.blocks.pages.contains_key(&(BASE >> 12)), "{place}");
            // The new code runs, and what waited is freed.
            assert_eq!(run(&mut cpu, 0), 2 * CHAIN + 2, "{place}");
            assert_eq!(run(&mut cpu, 1), 2 * CHAIN, "{place}");
            // The lists hold each block that is not freed, and no other.
            let cache = &cpu.blocks;
            assert!(cache.left.is_empty() && cache.replaced.is_empty());
            let stored = cache.young.len() + cache.old.len();
            let waiting = cache.retired.as_ref().map_or(0, ExactSizeIterator::len);
            let listed: usize = cache.pages.values().map(Vec::len).sum();
            let found = cache.entries.iter().flatten().count() + stored;
            let unlisted = if place == "retired" { waiting } else { 0 };
            assert_eq!(listed, found + waiting - unlisted, "{place}");
        }
    }

    /// macos-m1 card #3131, I2: another CPU writes into the page of a block
    /// while this one reads its code. The block can hold the old bytes. It
    /// runs once and no cache holds it, so the next run has the new code.
    #[test]
    fn a_block_whose_page_was_written_during_its_compile_is_never_published() {
        for jit in [false, true] {
            // movz x1, #1 ; add x0, x0, #1 ; b .-8
            let words = [0xd280_0021_u32, 0x9100_0400, 0x17ff_fffe];
            let mut data = vec![0u8; 0x1000];
            for (index, word) in words.iter().enumerate() {
                data[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
            }
            let mut cpu = Cpu::new(Named::new(data), State::reset(BASE));
            cpu.set_jit(jit).unwrap();
            cpu.set_superblocks(false);
            cpu.set_code_pages(true);
            cpu.settle();
            cpu.memory.strike = Some((BASE + 4, BASE, 0xd280_0041));
            // The first block, alone.
            let (count, _) = cpu.run_block(false).unwrap();
            assert_eq!(count, 3, "jit {jit}");
            assert!(cpu.memory.strike.is_none(), "jit {jit}");
            assert_eq!(cpu.state.x(1), 1, "jit {jit}: the block of the old code");
            assert_eq!(cpu.jit_counts().unpublished, 1, "jit {jit}");
            assert_eq!(cpu.blocks.entries.iter().flatten().count(), 0);
            assert!(cpu.blocks.pages.is_empty() && cpu.blocks.young.is_empty());
            assert_eq!(cpu.jit_links(), 0);
            // It started no epoch, and the new code runs and is kept.
            assert_eq!(cpu.run(300), Stop::Budget);
            assert_eq!(cpu.state.x(1), 2, "jit {jit}");
            assert_eq!(cpu.jit_counts().unpublished, 1, "jit {jit}");
            assert!(cpu.blocks.entries.iter().flatten().count() > 0);
        }
    }

    #[test]
    fn a_budget_stops_between_instructions_and_stepping_agrees_with_running() {
        let mut run = cpu(&LOOP);
        run.state.set_x(1, 50);
        let mut step = cpu(&LOOP);
        step.state.set_x(1, 50);
        for budget in [1u64, 2, 3, 4, 7, 64, 1] {
            assert_eq!(run.run(budget), Stop::Budget);
            for _ in 0..budget {
                step.step().unwrap();
            }
            assert_eq!(run.state, step.state, "after a budget of {budget}");
            assert_eq!(run.instructions, step.instructions);
        }
    }

    /// Stop G1440 (card #3222): a run of whole blocks ends before the block
    /// that does not fit and makes no block of one instruction, while an exact
    /// run makes them. A budget that holds no block still moves the CPU on.
    #[test]
    fn a_run_of_whole_blocks_ends_before_the_block_that_does_not_fit() {
        for jit in [false, true] {
            let start = || {
                let mut cpu = cpu(&LOOP);
                if jit {
                    cpu.set_jit(true).unwrap();
                }
                cpu.state.set_x(1, 1 << 40);
                cpu
            };
            let singles = |cpu: &Cpu<FlatMemory>| cpu.singles.entries.iter().flatten().count();
            // The loop is a block of three instructions: 1,000 is no multiple.
            let mut exact = start();
            assert_eq!(exact.run(1000), Stop::Budget);
            assert_eq!(exact.instructions, 1000, "jit {jit}");
            assert!(singles(&exact) > 0, "jit {jit}");

            let mut whole = start();
            for _ in 0..20 {
                let before = whole.instructions;
                assert_eq!(whole.run_blocks(1000), Stop::Budget);
                let ran = whole.instructions - before;
                assert!((1000 - 63..=1000).contains(&ran), "jit {jit}: {ran}");
                assert_eq!(whole.state.pc(), BASE, "jit {jit}: at a block head");
            }
            assert_eq!(singles(&whole), 0, "jit {jit}");

            // The state is that of an exact run of as many instructions.
            let mut same = start();
            assert_eq!(same.run(whole.instructions), Stop::Budget);
            assert_eq!(whole.state, same.state, "jit {jit}");

            // Too small for the block: one instruction runs.
            let before = whole.instructions;
            assert_eq!(whole.run_blocks(2), Stop::Budget);
            assert_eq!(whole.instructions, before + 1, "jit {jit}");
        }
    }

    /// The vector table of the tests: `VBAR_EL1` points at the second page.
    const VECTORS: u64 = BASE + 0x1000;

    fn with_vectors(words: &[u32]) -> Cpu<FlatMemory> {
        let mut cpu = cpu(words);
        cpu.state.system.regs[reg::VBAR_EL1] = VECTORS;
        cpu
    }

    fn sync(exception: Exception, from: u64, to: u64) -> Option<Taken> {
        Some(Taken {
            cause: Cause::Exception(exception),
            from,
            to,
        })
    }

    #[test]
    fn what_cannot_run_is_an_exception_of_the_guest() {
        // Outside the memory: an instruction abort, with the PC in FAR_EL1.
        let mut cpu = with_vectors(&[]);
        cpu.state.set_pc(0x1000);
        cpu.step().unwrap();
        assert_eq!(
            cpu.taken,
            sync(
                Exception::InstructionAbort(exception::EXTERNAL),
                0x1000,
                VECTORS + 0x200
            )
        );
        assert_eq!(cpu.state.system.regs[reg::ESR_EL1], 0x8600_0010);
        assert_eq!(cpu.state.system.regs[reg::FAR_EL1], 0x1000);
        assert_eq!(cpu.state.system.regs[reg::ELR_EL1], 0x1000);
        // A PC above the 40 bits of a physical address: an address size fault.
        cpu.state.set_pc(1 << 40);
        cpu.step().unwrap();
        assert_eq!(cpu.state.system.regs[reg::ESR_EL1], 0x8600_0000);
        assert_eq!(cpu.state.system.regs[reg::FAR_EL1], 1 << 40);
        // Not a multiple of four.
        cpu.state.set_pc(BASE + 2);
        cpu.step().unwrap();
        assert_eq!(
            cpu.taken,
            sync(Exception::PcAlignment, BASE + 2, VECTORS + 0x200)
        );
        assert_eq!(cpu.state.system.regs[reg::ESR_EL1], 0x8a00_0000);
        assert_eq!(cpu.state.system.regs[reg::FAR_EL1], BASE + 2);
        // An encoding that no record of the selected sets matches: an add
        // with the immediate shift 2, which tables/constraints.toml refuses.
        // The block ends in it, and the log of the CPU names it once.
        let mut cpu = with_vectors(&[0x9100_0400, 0x9180_0400]);
        assert_eq!(cpu.run(2), Stop::Budget);
        assert_eq!(
            cpu.taken,
            sync(Exception::Undefined, BASE + 4, VECTORS + 0x200)
        );
        assert_eq!(cpu.state.x(0), 1);
        assert_eq!(cpu.instructions, 2);
        assert_eq!(cpu.state.system.regs[reg::ESR_EL1], 0x0200_0000);
        assert_eq!(cpu.state.system.regs[reg::ELR_EL1], BASE + 4);
        assert_eq!(cpu.state.system.regs[reg::SPSR_EL1], 0x3c5);
        assert_eq!(
            cpu.unknown.iter().copied().collect::<Vec<_>>(),
            vec![Unknown::Encoding(0x9180_0400)]
        );
        assert_eq!(
            Unknown::Encoding(0x9180_0400).to_string(),
            "undefined instruction 91800400"
        );
        // UDF is undefined and is no unknown encoding.
        let mut cpu = with_vectors(&[0]);
        cpu.step().unwrap();
        assert_eq!(cpu.taken, sync(Exception::Undefined, BASE, VECTORS + 0x200));
        assert!(cpu.unknown.is_empty());
        // A guest whose vector is not in the memory takes one abort after the
        // other, and the budget still ends the run.
        let mut cpu = self::cpu(&[0]);
        assert_eq!(cpu.run(10), Stop::Budget);
        assert_eq!(cpu.exceptions, 10);
        assert_eq!(cpu.state.pc(), 0x200);
    }

    // The words of the system tests.
    const SVC_7: u32 = 0xd400_00e1;
    const HVC_0: u32 = 0xd400_0002;
    const SMC_5: u32 = 0xd400_00a3;
    const ERET: u32 = 0xd69f_03e0;
    const WFI: u32 = 0xd503_207f;
    const WFE: u32 = 0xd503_205f;
    const NOP: u32 = 0xd503_201f;

    fn mrs(rt: u32, name: &str) -> u32 {
        0xd520_0000 | u32::from(sysreg::ROWS[sysreg::index(name)].encoding) << 5 | rt
    }

    fn msr(name: &str, rt: u32) -> u32 {
        0xd500_0000 | u32::from(sysreg::ROWS[sysreg::index(name)].encoding) << 5 | rt
    }

    /// Put `words` at the vector that EL0 takes its synchronous exceptions
    /// to, and at the one of EL1 with SP_EL1.
    fn handler(cpu: &mut Cpu<FlatMemory>, words: &[u32]) {
        for offset in [0x200u64, 0x400] {
            for (index, word) in words.iter().enumerate() {
                cpu.memory
                    .write(VECTORS + offset + 4 * index as u64, &word.to_le_bytes())
                    .unwrap();
            }
        }
    }

    #[test]
    fn a_system_call_from_el0_and_its_return() {
        // svc #7 ; add x0, x0, #1. The handler: add x1, x1, #1 ; eret.
        let mut cpu = with_vectors(&[SVC_7, 0x9100_0400]);
        handler(&mut cpu, &[0x9100_0421, ERET]);
        assert!(cpu.state.set_cpsr(0x2000_0000));
        cpu.state.slots[slot::SP_EL0] = 0x1000;
        cpu.state.slots[slot::SP_EL1] = 0x2000;
        cpu.step().unwrap();
        assert_eq!(
            cpu.taken,
            sync(Exception::SupervisorCall(7), BASE, VECTORS + 0x400)
        );
        assert_eq!(cpu.state.cpsr(), 0x3c5);
        assert_eq!(cpu.state.sp(), 0x2000);
        assert_eq!(cpu.state.system.regs[reg::ESR_EL1], 0x5600_0007);
        assert_eq!(cpu.state.system.regs[reg::ELR_EL1], BASE + 4);
        assert_eq!(cpu.state.system.regs[reg::SPSR_EL1], 0x2000_0000);
        assert_eq!(cpu.run(3), Stop::Budget);
        assert_eq!((cpu.state.x(0), cpu.state.x(1)), (1, 1));
        assert_eq!(cpu.state.cpsr(), 0x2000_0000);
        assert_eq!(cpu.state.sp(), 0x1000);
        assert_eq!(cpu.state.pc(), BASE + 8);
        // ERET at EL0 is undefined.
        let mut cpu = with_vectors(&[ERET]);
        assert!(cpu.state.set_cpsr(0));
        cpu.step().unwrap();
        assert_eq!(cpu.taken, sync(Exception::Undefined, BASE, VECTORS + 0x400));
        // A return to a state that does not exist leaves the level, and the
        // next instruction takes the Illegal Execution State exception.
        let mut cpu = with_vectors(&[ERET, NOP]);
        cpu.state.system.regs[reg::SPSR_EL1] = 0x3c9;
        cpu.state.system.regs[reg::ELR_EL1] = BASE + 4;
        cpu.step().unwrap();
        assert_eq!(cpu.taken, None);
        assert_eq!(cpu.state.cpsr(), 0x0010_03c5);
        cpu.step().unwrap();
        assert_eq!(
            cpu.taken,
            sync(Exception::IllegalState, BASE + 4, VECTORS + 0x200)
        );
        assert_eq!(cpu.state.system.regs[reg::ESR_EL1], 0x3a00_0000);
        assert_eq!(cpu.state.system.regs[reg::SPSR_EL1], 0x0010_03c5);
        assert_eq!(cpu.state.cpsr(), 0x3c5);
        // A fetch that fails comes first: a PC that is not a multiple of
        // four, and then an address without memory.
        for (target, exception) in [
            (BASE + 6, Exception::PcAlignment),
            (
                0x7000_03c4,
                Exception::InstructionAbort(exception::EXTERNAL),
            ),
        ] {
            let mut cpu = with_vectors(&[ERET]);
            cpu.state.system.regs[reg::SPSR_EL1] = 0x3c9;
            cpu.state.system.regs[reg::ELR_EL1] = target;
            cpu.step().unwrap();
            assert!(cpu.state.il);
            cpu.step().unwrap();
            assert_eq!(
                cpu.taken,
                sync(exception, target, VECTORS + 0x200),
                "{target:#x}"
            );
        }
    }

    /// Card #1521: an alignment guard whose condition folds, because the
    /// low bits of its address are constants, takes the address of its
    /// fault as the interpreter does, in a block and in compiled code. The
    /// block: movk x0, #0x6737 ; ld2r {v30.2s, v31.2s}, [x0] ; hvc #0, with
    /// the MMU off, so that the block is strict.
    #[test]
    fn a_folded_alignment_guard_faults_at_its_address() {
        let address = (BASE & !0xffff) | 0x6737;
        for jit in [false, true] {
            let mut cpu = with_vectors(&[0xf28c_e6e0, 0x0d60_c81e, HVC_0]);
            cpu.memory
                .write(VECTORS + 0x200, &HVC_0.to_le_bytes())
                .unwrap();
            cpu.set_jit(jit).unwrap();
            for run in 0..3 {
                cpu.state.set_pc(BASE);
                cpu.state.set_x(0, BASE);
                cpu.state.system.regs[reg::FAR_EL1] = 0;
                let stop = cpu.run(100);
                assert!(matches!(stop, Stop::Hypercall { .. }), "{stop:?}");
                assert_eq!(
                    cpu.taken.map(|taken| (taken.from, taken.to)),
                    Some((BASE + 4, VECTORS + 0x200)),
                    "jit {jit}, run {run}"
                );
                assert_eq!(cpu.state.system.regs[reg::ESR_EL1], 0x9600_0021);
                assert_eq!(
                    cpu.state.system.regs[reg::FAR_EL1],
                    address,
                    "jit {jit}, run {run}"
                );
            }
            assert_eq!(cpu.jit_counts().compiled_runs > 0, jit);
        }
    }

    /// A CPU for the tests of card T3-D2: the interpreter, or the JIT with
    /// chaining and the misses of the jump cache served, with the last
    /// instructions of blocks served in code or not.
    fn terminal_cpu(words: &[u32], jit: Option<bool>) -> Cpu<FlatMemory> {
        let mut cpu = with_vectors(words);
        if let Some(terminal) = jit {
            cpu.set_jit(true).unwrap();
            cpu.set_chaining(true).unwrap();
            cpu.chaining.serve = true;
            cpu.chaining.terminal = terminal;
        }
        cpu
    }

    /// What the tests of card T3-D2 compare between the interpreter and
    /// the JIT.
    fn terminal_view(cpu: &Cpu<FlatMemory>) -> Vec<u64> {
        let regs = &cpu.state.system.regs;
        let mut view: Vec<u64> = (0..4).map(|n| cpu.state.x(n)).collect();
        view.extend([
            cpu.state.pc(),
            u64::from(cpu.state.cpsr()),
            cpu.state.sp(),
            cpu.instructions,
            cpu.exceptions,
            regs[reg::ESR_EL1],
            regs[reg::ELR_EL1],
            regs[reg::SPSR_EL1],
            regs[reg::TTBR0_EL1],
        ]);
        view
    }

    #[test]
    fn system_calls_and_their_returns_are_served_in_compiled_code() {
        // EL0: add x0, x0, #1 ; svc #7 ; b -8. The handler: add x1, x1, #1 ;
        // <change> ; mrs x3, cntvct_el0 ; eret. The change is a new table base
        // from x1, which keeps the jump cache (card #3048), or a tlbi vmalle1,
        // which empties it each time and ends the run.
        const TLBI_VMALLE1: u32 = 0xd508_871f;
        served_system_calls(msr("TTBR0_EL1", 1), false);
        served_system_calls(TLBI_VMALLE1, true);
    }

    fn served_system_calls(change: u32, empties: bool) {
        let make = |jit| {
            let mut cpu = terminal_cpu(&[0x9100_0400, SVC_7, 0x17ff_fffe], jit);
            handler(&mut cpu, &[0x9100_0421, change, mrs(3, "CNTVCT_EL0"), ERET]);
            cpu.clock = Clock::Manual(77);
            assert!(cpu.state.set_cpsr(0));
            cpu.state.slots[slot::SP_EL0] = 0x1000;
            cpu.state.slots[slot::SP_EL1] = 0x2000;
            cpu
        };
        let mut interpreted = make(None);
        let mut served = make(Some(true));
        let mut returned = make(Some(false));
        for cpu in [&mut interpreted, &mut served, &mut returned] {
            assert_eq!(cpu.run(4000), Stop::Budget);
        }
        assert_eq!(interpreted.state.x(3), 77);
        assert!(interpreted.state.x(1) > 500, "{}", interpreted.state.x(1));
        for cpu in [&served, &returned] {
            assert_eq!(terminal_view(cpu), terminal_view(&interpreted));
            assert_eq!(cpu.taken, interpreted.taken);
        }
        let (served, returned) = (served.jit_counts(), returned.jit_counts());
        let sum = |counts: &[u64; TERMINAL_KINDS]| counts.iter().sum::<u64>();
        assert_eq!(sum(&returned.terminal_served), 0, "{returned:?}");
        assert!(returned.returns_terminal > 2000, "{returned:?}");
        if empties {
            assert!(served.shared_clears > 500, "{served:?}");
            return;
        }
        // Four of every seven instructions end a block: each is served but
        // those of the first round, which compiles the blocks.
        assert!(sum(&served.terminal_served) > 2000, "{served:?}");
        assert!(sum(&served.terminal_returns) < 20, "{served:?}");
        assert!(served.compiled_runs < 20, "{served:?}");
        for kind in [0, 3, 4, 5] {
            assert!(served.terminal_served[kind] > 500, "{kind}: {served:?}");
        }
        assert!(served.jump_spaces > 500, "{served:?}");
        assert_eq!(served.shared_clears, 0, "{served:?}");
    }

    #[test]
    fn an_interrupt_that_a_served_instruction_unmasks_is_taken_by_the_loop() {
        // EL1: add x0, x0, #1 ; dc zva, x2 ; msr daifclr, #2 ; add x1, x1, #1 ;
        // b -16, with the IRQ line high. The vector of an IRQ from EL1 with
        // SP_EL1: add x2, x2, #1 ; b -4.
        let make = |jit| {
            let mut cpu = terminal_cpu(
                &[
                    0x9100_0400,
                    0xd50b_7422,
                    0xd503_42ff,
                    0x9100_0421,
                    0x17ff_fffc,
                ],
                jit,
            );
            for (index, word) in [0x9100_0442u32, 0x17ff_ffff].iter().enumerate() {
                cpu.memory
                    .write(VECTORS + 0x280 + 4 * index as u64, &word.to_le_bytes())
                    .unwrap();
            }
            cpu.state.set_x(2, BASE + 0x1800);
            cpu.irq = true;
            cpu
        };
        let mut interpreted = make(None);
        let mut served = make(Some(true));
        for cpu in [&mut interpreted, &mut served] {
            assert_eq!(cpu.run(300), Stop::Budget);
        }
        assert_eq!(terminal_view(&served), terminal_view(&interpreted));
        assert_eq!(served.taken, interpreted.taken);
        assert_eq!(interpreted.exceptions, 1);
        assert_eq!(interpreted.state.x(1), 0);
        assert!(interpreted.state.x(2) > 100);
    }

    #[test]
    fn hypercalls_leave_the_core_with_their_conduit() {
        let mut cpu = with_vectors(&[HVC_0, SMC_5, NOP]);
        assert_eq!(
            cpu.run(10),
            Stop::Hypercall {
                conduit: Conduit::Hvc,
                immediate: 0,
                pc: BASE
            }
        );
        assert_eq!(cpu.state.pc(), BASE + 4);
        assert_eq!(cpu.taken, None);
        assert_eq!(
            cpu.step(),
            Err(Stop::Hypercall {
                conduit: Conduit::Smc,
                immediate: 5,
                pc: BASE + 4
            })
        );
        assert_eq!(cpu.state.pc(), BASE + 8);
        // A machine that does not serve the call refuses it.
        cpu.refuse_hypercall(BASE + 4);
        assert_eq!(
            cpu.taken,
            sync(Exception::Undefined, BASE + 4, VECTORS + 0x200)
        );
        assert_eq!(cpu.state.system.regs[reg::ELR_EL1], BASE + 4);
        // From EL0 neither call exists.
        for word in [HVC_0, SMC_5] {
            let mut cpu = with_vectors(&[word]);
            assert!(cpu.state.set_cpsr(0));
            cpu.step().unwrap();
            assert_eq!(cpu.taken, sync(Exception::Undefined, BASE, VECTORS + 0x400));
        }
        // SMC is no unknown encoding.
        assert!(cpu.unknown.is_empty());
    }

    #[test]
    fn an_interrupt_line_is_taken_between_blocks_when_its_mask_is_clear() {
        let mut cpu = with_vectors(&LOOP);
        cpu.state.set_x(1, 1000);
        cpu.irq = true;
        // Masked at the reset: the loop runs.
        assert_eq!(cpu.run(30), Stop::Budget);
        assert_eq!(cpu.taken, None);
        // msr daifclr, #2 in the loop would unmask. Here the owner does.
        cpu.state.daif = 0b1101;
        let before = cpu.state.pc();
        cpu.step().unwrap();
        assert_eq!(
            cpu.taken,
            Some(Taken {
                cause: Cause::Interrupt(exception::Interrupt::Irq),
                from: before,
                to: VECTORS + 0x280
            })
        );
        assert_eq!(cpu.state.system.regs[reg::ELR_EL1], before);
        assert_eq!(cpu.state.daif, 0xf);
        // FIQ has its own mask and its own vector, from EL0 too.
        let mut cpu = with_vectors(&LOOP);
        assert!(cpu.state.set_cpsr(0x80));
        cpu.fiq = true;
        cpu.irq = true;
        assert_eq!(cpu.run(1), Stop::Budget);
        assert_eq!(cpu.state.pc(), VECTORS + 0x500);
        assert_eq!(cpu.state.system.regs[reg::SPSR_EL1], 0x80);
        assert_eq!(cpu.instructions, 0);
    }

    #[test]
    fn wfi_halts_until_a_line_is_high_and_traps_from_el0() {
        let mut cpu = with_vectors(&[WFI, NOP, WFI, WFE, NOP]);
        assert_eq!(cpu.run(10), Stop::Halt);
        assert_eq!(cpu.state.pc(), BASE + 4);
        // A masked line still wakes the CPU: the second WFI runs through.
        cpu.irq = true;
        assert_eq!(cpu.run(4), Stop::Budget);
        assert_eq!(cpu.state.pc(), BASE + 20);
        assert_eq!(cpu.taken, None);
        // At EL0 with SCTLR_EL1.nTWI clear, WFI is trapped. WFE likewise.
        for (word, wfe, bit) in [(WFI, false, sctlr::NTWI), (WFE, true, sctlr::NTWE)] {
            let mut cpu = with_vectors(&[word, NOP]);
            assert!(cpu.state.set_cpsr(0x3c0));
            cpu.irq = true;
            cpu.state.system.regs[reg::SCTLR_EL1] &= !bit;
            cpu.step().unwrap();
            assert_eq!(
                cpu.taken,
                sync(Exception::WaitTrap(wfe), BASE, VECTORS + 0x400)
            );
            assert_eq!(
                cpu.state.system.regs[reg::ESR_EL1],
                0x07e0_0000 | u64::from(wfe)
            );
            // With the bit set, as it is after the reset, it runs.
            let mut cpu = with_vectors(&[word, NOP]);
            assert!(cpu.state.set_cpsr(0x3c0));
            cpu.irq = true;
            assert_ne!(cpu.state.system.regs[reg::SCTLR_EL1] & bit, 0);
            cpu.step().unwrap();
            assert_eq!(cpu.taken, None);
            assert_eq!(cpu.state.pc(), BASE + 4);
        }
    }

    #[test]
    fn the_timer_raises_its_line_and_the_interrupt_wakes_wfi() {
        // msr cntv_cval_el0, x0 ; msr cntv_ctl_el0, x1 ; mrs x2, cntv_ctl_el0 ;
        // mrs x3, cntvct_el0 ; wfi ; nop
        let mut cpu = with_vectors(&[
            msr("CNTV_CVAL_EL0", 0),
            msr("CNTV_CTL_EL0", 1),
            mrs(2, "CNTV_CTL_EL0"),
            mrs(3, "CNTVCT_EL0"),
            WFI,
            NOP,
        ]);
        cpu.clock = Clock::Manual(100);
        cpu.state.set_x(0, 500);
        cpu.state.set_x(1, 1);
        assert_eq!(cpu.run(10), Stop::Halt);
        assert_eq!((cpu.state.x(2), cpu.state.x(3)), (1, 100));
        assert_eq!(cpu.timer_lines(), timer::Lines::default());
        assert_eq!(cpu.timer_deadline(), Some(500));
        // The machine waits until the deadline and wires the line to IRQ.
        cpu.clock = Clock::Manual(500);
        assert!(cpu.timer_lines().virtual_);
        assert_eq!(cpu.timer_deadline(), None);
        cpu.irq = cpu.timer_lines().virtual_;
        cpu.state.daif = 0;
        cpu.step().unwrap();
        assert_eq!(
            cpu.taken.map(|taken| (taken.from, taken.to)),
            Some((BASE + 20, VECTORS + 0x280))
        );
        // The handler masks the timer, and the line falls.
        cpu.state.system.timers[1].set_control(3);
        assert!(!cpu.timer_lines().virtual_);
    }

    #[test]
    fn an_fp_instruction_traps_while_cpacr_disables_fp() {
        // fadd d0, d1, d2 ; msr cpacr_el1, x0 ; fadd d0, d1, d2
        let mut cpu = with_vectors(&[0x1e62_2820, msr("CPACR_EL1", 0), 0x1e62_2820]);
        handler(
            &mut cpu,
            &[0x9100_0421, 0xd538_4031, 0x9100_1231, 0xd518_4031, ERET],
        );
        cpu.state.set_x(0, 3 << 20);
        cpu.step().unwrap();
        assert_eq!(cpu.taken, sync(Exception::FpAccess, BASE, VECTORS + 0x200));
        assert_eq!(cpu.state.system.regs[reg::ESR_EL1], 0x1fe0_0000);
        assert_eq!(cpu.state.system.regs[reg::ELR_EL1], BASE);
        // The handler skips the instruction (mrs x17, elr_el1 ; add x17,
        // x17, #4 ; msr elr_el1, x17), the guest enables FP, and the block
        // that follows is lifted for the new context.
        cpu.state.set_v(1, u128::from(1.5f64.to_bits()));
        cpu.state.set_v(2, u128::from(2.25f64.to_bits()));
        assert_eq!(cpu.run(7), Stop::Budget);
        assert!(cpu.state.context.fp);
        assert_eq!(cpu.state.v(0), u128::from(3.75f64.to_bits()));
        assert_eq!(cpu.exceptions, 1);
    }

    #[test]
    fn a_read_of_a_stored_register_stays_in_its_block() {
        // mrs x0, tpidr_el1 ; add x0, x0, #1 ; mrs x1, tpidr_el0 ;
        // mrs x2, midr_el1 ; mrs xzr, tpidr_el1 ; mrs x3, cntvct_el0 ; b .
        let words = [
            mrs(0, "TPIDR_EL1"),
            0x9100_0400,
            mrs(1, "TPIDR_EL0"),
            mrs(2, "MIDR_EL1"),
            mrs(31, "TPIDR_EL1"),
            mrs(3, "CNTVCT_EL0"),
            0x1400_0000,
        ];
        let mut cpu = with_vectors(&words);
        cpu.state.system.regs[sysreg::index("TPIDR_EL1")] = 0x1000;
        cpu.state.system.regs[sysreg::index("TPIDR_EL0")] = 0x2000;
        cpu.clock = Clock::Manual(77);
        assert_eq!(cpu.run(64), Stop::Budget);
        // The counter is computed, so it ends the block. The five
        // instructions before it are one block with it, and the branch to
        // itself is the second block.
        assert_eq!(cpu.translations, 2);
        assert_eq!(
            (
                cpu.state.x(0),
                cpu.state.x(1),
                cpu.state.x(2),
                cpu.state.x(3)
            ),
            (0x1001, 0x2000, 0x000f_3d00, 77)
        );
        // Stepping gives the same, and a second run of the cached block
        // reads the words as they are then.
        let mut step = with_vectors(&words);
        step.state.system.regs[sysreg::index("TPIDR_EL1")] = 0x1000;
        step.state.system.regs[sysreg::index("TPIDR_EL0")] = 0x2000;
        step.clock = Clock::Manual(77);
        for _ in 0..7 {
            step.step().unwrap();
        }
        assert_eq!(step.state.slots[..31], cpu.state.slots[..31]);
        cpu.state.system.regs[sysreg::index("TPIDR_EL1")] = 0x5000;
        cpu.state.set_pc(BASE);
        assert_eq!(cpu.run(7), Stop::Budget);
        assert_eq!(cpu.state.x(0), 0x5001);
        assert_eq!(cpu.translations, 2);
        // At EL0 only what EL0 may read without a control bit stays inside:
        // TPIDR_EL1 is undefined there, and CTR_EL0 asks SCTLR_EL1.
        let stored = |name, el| sysreg::reads_stored(sysreg::index(name), el).is_some();
        assert!(stored("TPIDR_EL0", 0));
        assert!(!stored("TPIDR_EL1", 0));
        assert!(!stored("CTR_EL0", 0));
        assert!(stored("CTR_EL0", 1));
        assert!(!stored("OSLAR_EL1", 1));
        let mut user = with_vectors(&[mrs(0, "TPIDR_EL1")]);
        assert!(user.state.set_cpsr(0x3c0));
        user.step().unwrap();
        assert_eq!(
            user.taken,
            sync(Exception::Undefined, BASE, VECTORS + 0x400)
        );
    }

    /// The states that the tests of card #3123 (G821) read every register
    /// in: each word a value of its own, at `el`, with the bits that trap or
    /// gate a register clear in the round 0, set in the round 1 and random
    /// after it, and SPRR and GXF on and off.
    fn register_state(
        model: &'static sysreg::CpuModel,
        el: u8,
        round: u64,
        random: &mut impl FnMut() -> u64,
    ) -> State {
        let el2 = model.extensions.contains(Extensions::EL2);
        let mut state = match el {
            2 => State::reset_at_el2(BASE, model),
            _ => State::reset_as(BASE, model),
        };
        for (row, word) in sysreg::ROWS.iter().zip(&mut state.system.regs) {
            // Nothing writes a register that the model does not have.
            let has = model.extensions.contains(row.needs);
            if has && row.kind == sysreg::Kind::Stored && row.mask != 0 {
                *word = random();
            }
        }
        for slot in &mut state.slots[slot::X0..slot::X0 + 31] {
            *slot = random().into();
        }
        state.slots[slot::SP_EL0] = random().into();
        state.slots[slot::SP_EL1] = random().into();
        let mut bits = |set: u64| match round {
            0 => 0,
            1 => set,
            _ => random() & set,
        };
        let user = sctlr::UMA | sctlr::UCT | sctlr::DZE | sctlr::UCI;
        // The MMU stays off, so the PC is an address of the memory.
        let mut set = |name: &str, value: u64| {
            state.system.regs[sysreg::index(name)] = value;
        };
        set("SCTLR_EL1", bits(user));
        set("CPACR_EL1", bits(3 << 20));
        set("CNTKCTL_EL1", bits(0x3ff));
        set("MDSCR_EL1", bits(1 << 12));
        if el2 {
            // TGE is not set while EL1 runs.
            let tge = if el == 1 { 0 } else { sysreg::HCR_TGE };
            let traps = sysreg::HCR_TVM
                | sysreg::HCR_TRVM
                | sysreg::HCR_TID1
                | sysreg::HCR_TID2
                | sysreg::HCR_TID3
                | sysreg::HCR_TACR
                | sysreg::HCR_TIDCP
                | sysreg::HCR_TLOR
                | sysreg::HCR_TDZ
                | tge;
            set("HCR_EL2", sysreg::HCR_E2H | sysreg::HCR_RW | bits(traps));
            set("SCTLR_EL2", bits(user));
            set("MDCR_EL2", bits(3 << 9));
            set("CPTR_EL2", bits(1 << 31 | 3 << 20));
            set("CNTHCTL_EL2", bits(0xfff));
        }
        state.context.el = el;
        state.context.sp_sel = round & 1 == 0;
        state.daif = random() as u8 & 15;
        if crate::gxf::present(&state) {
            let mut words = state.gxf.words();
            words.iter_mut().for_each(|word| *word = random());
            words[0] = u64::from(el != 0 && round & 2 != 0);
            words[1] = u64::from(round % 3 != 1);
            words[2] = u64::from(round % 5 != 2);
            state.gxf = crate::gxf::Gxf::of_words(&words).unwrap();
        }
        state.refresh();
        state
    }

    fn register_random() -> impl FnMut() -> u64 {
        let mut seed = 0x3123_9e37_79b9_7f4au64;
        move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        }
    }

    /// Every register with a name, those of SPRR and GXF among them.
    fn register_encodings() -> Vec<u16> {
        sysreg::ROWS
            .iter()
            .map(|row| row.encoding)
            .chain(crate::gxf::REGISTERS.iter().map(|(_, encoding)| *encoding))
            .collect()
    }

    const REGISTER_MODELS: [&sysreg::CpuModel; 3] =
        [&sysreg::V8_0, &sysreg::V8_5_EL2, &sysreg::APPLE_M1_ICESTORM];

    /// Card #3123, G821: an `MRS` of every register, at EL0, EL1 and EL2,
    /// guarded and not, under the bits that trap it clear, set and random,
    /// gives as an instruction of a block what the loop gives: the value, or
    /// the exception.
    #[test]
    fn an_mrs_in_a_block_reads_and_traps_as_the_loop_does() {
        let mut random = register_random();
        let mut inside = std::collections::BTreeMap::new();
        for model in REGISTER_MODELS {
            let levels = if model.extensions.contains(Extensions::EL2) {
                0..3
            } else {
                0..2
            };
            for el in levels {
                for round in 0..8 {
                    let state = register_state(model, el, round, &mut random);
                    let encodings = register_encodings();
                    let words: Vec<u32> = encodings
                        .iter()
                        .map(|encoding| 0xd520_0000 | u32::from(*encoding) << 5 | 3)
                        .collect();
                    let mut block = cpu(&words);
                    let mut looped = cpu(&words);
                    for cpu in [&mut block, &mut looped] {
                        cpu.clock = Clock::Manual(77);
                        cpu.replace_state(state.clone());
                    }
                    for (pc, encoding) in (BASE..).step_by(4).zip(encodings) {
                        for cpu in [&mut block, &mut looped] {
                            cpu.state = state.clone();
                            cpu.state.set_pc(pc);
                            cpu.side.mmu.set_pan(state.pan);
                            cpu.side.mmu.sync(&state);
                            cpu.taken = None;
                        }
                        block.step().unwrap();
                        looped.trap(pc, Trap::Mrs { encoding, rt: 3 }).unwrap();
                        block.state.retired = 0;
                        let at =
                            format!("{encoding:#x} on {} at EL{el}, round {round}", model.name);
                        assert_eq!(block.taken, looped.taken, "{at}");
                        assert!(block.state == looped.state, "{at}: the states differ");
                        if stored::source(encoding, state.context).is_some() {
                            assert_eq!(looped.taken, None, "{at}: a trap");
                            inside
                                .entry((model.name, el))
                                .or_insert_with(std::collections::BTreeSet::new)
                                .insert(encoding);
                        }
                    }
                }
            }
        }
        // The registers that a login of macOS reads most (card #3111, F6)
        // are read inside a block at EL2.
        let names = [
            "DAIF",
            "CurrentEL",
            "SPSel",
            "ESR_EL1",
            "FAR_EL1",
            "ELR_EL1",
            "SPSR_EL1",
            "TPIDR_EL0",
            "TPIDR_EL1",
            "SP_EL0",
        ];
        use crate::gxf;
        let apple = &inside[&(sysreg::APPLE_M1_ICESTORM.name, 2)];
        for encoding in names
            .iter()
            .map(|name| sysreg::ROWS[sysreg::index(name)].encoding)
            .chain([
                gxf::GXF_STATUS_EL1,
                gxf::SPSR_GL1,
                gxf::ASPSR_GL1,
                gxf::ESR_GL1,
                gxf::ELR_GL1,
                gxf::TPIDR_GL2,
                gxf::SPRR_PERM_EL1,
            ])
        {
            assert!(apple.contains(&encoding), "{encoding:#x}");
        }
        // Those that must stay outside, at every level.
        for name in [
            "ISR_EL1",
            "CNTVCT_EL0",
            "CNTPCT_EL0",
            "CNTV_CTL_EL0",
            "CNTP_TVAL_EL0",
        ] {
            let encoding = sysreg::ROWS[sysreg::index(name)].encoding;
            assert!(
                inside.values().all(|set| !set.contains(&encoding)),
                "{name}"
            );
        }
        // At EL0 only the names that no bit gates.
        for ((_, el), set) in &inside {
            if *el == 0 {
                for encoding in set {
                    let row = &sysreg::ROWS[sysreg::find(*encoding).unwrap()];
                    assert_eq!(row.gate, sysreg::Gate::Open, "{}", row.name);
                }
            }
        }
    }

    /// Card #3123, G821: compiled code loads each of those registers from
    /// the state, in one block with what follows, and K3 agrees.
    #[test]
    fn compiled_code_reads_the_registers_of_a_block_from_the_state() {
        use crate::oracle::jitdiff::Runner;
        let mut random = register_random();
        for model in REGISTER_MODELS {
            let top = if model.extensions.contains(Extensions::EL2) {
                2
            } else {
                1
            };
            for el in 0..=top {
                for round in 0..4 {
                    let state = register_state(model, el, round, &mut random);
                    let encodings: Vec<u16> = register_encodings()
                        .into_iter()
                        .filter(|encoding| stored::source(*encoding, state.context).is_some())
                        .collect();
                    for chunk in encodings.chunks(28) {
                        // Each into a register of its own, and a branch to
                        // itself.
                        let words: Vec<u32> = chunk
                            .iter()
                            .enumerate()
                            .map(|(rt, encoding)| {
                                0xd520_0000 | u32::from(*encoding) << 5 | rt as u32
                            })
                            .chain([0x1400_0000])
                            .collect();
                        let expected: Vec<u64> = chunk
                            .iter()
                            .map(|encoding| {
                                let mut looped = cpu(&words);
                                looped.replace_state(state.clone());
                                looped
                                    .trap(
                                        BASE,
                                        Trap::Mrs {
                                            encoding: *encoding,
                                            rt: 3,
                                        },
                                    )
                                    .unwrap();
                                looped.state.x(3)
                            })
                            .collect();
                        for runner in [Runner::Jit, Runner::Checked] {
                            let mut cpu = cpu(&words);
                            runner.apply(&mut cpu);
                            cpu.replace_state(state.clone());
                            assert_eq!(cpu.run(200), Stop::Budget, "{runner:?}");
                            assert_eq!(cpu.taken, None);
                            let got: Vec<u64> = (0..chunk.len()).map(|n| cpu.state.x(n)).collect();
                            assert_eq!(
                                got, expected,
                                "{} EL{el} {runner:?} {chunk:x?}",
                                model.name
                            );
                            // One block for all of them, and the branch, also
                            // as what a budget leaves of it.
                            assert!(cpu.translations <= 3, "{} in {chunk:x?}", cpu.translations);
                        }
                    }
                }
            }
        }
    }

    /// `dc zva, x<rt>`.
    const fn dc_zva(rt: u32) -> u32 {
        0xd50b_7420 | rt
    }

    /// Card #3123, G822: `DC ZVA` at EL0, EL1 and EL2, guarded and not, under
    /// the bits that trap it clear, set and random, does in a block what the
    /// loop does: the same memory, or the same exception. Its address is
    /// inside the memory, where it has no alignment, and outside.
    #[test]
    fn a_dc_zva_in_a_block_clears_and_traps_as_the_loop_does() {
        let mut random = register_random();
        let (mut inside, mut trapped) = (0, 0);
        for model in REGISTER_MODELS {
            let top = if model.extensions.contains(Extensions::EL2) {
                2
            } else {
                1
            };
            for el in 0..=top {
                for round in 0..16 {
                    for address in [BASE + 0x1a73, 0x1234_5678] {
                        let mut state = register_state(model, el, round, &mut random);
                        state.set_x(1, address);
                        inside += u32::from(state.context.zva);
                        let mut block = cpu(&[dc_zva(1)]);
                        let mut looped = cpu(&[dc_zva(1)]);
                        for cpu in [&mut block, &mut looped] {
                            cpu.memory.write(BASE + 0x1a00, &[0xa5; 0x100]).unwrap();
                            cpu.replace_state(state.clone());
                        }
                        block.step().unwrap();
                        let trap = Trap::Sys {
                            encoding: crate::asked::DC_ZVA,
                            rt: 1,
                            read: false,
                        };
                        looped.trap(BASE, trap).unwrap();
                        block.state.retired = 0;
                        let at = format!("{} at EL{el}, round {round}", model.name);
                        assert_eq!(block.taken, looped.taken, "{at}");
                        assert!(block.state == looped.state, "{at}: the states differ");
                        let mut bytes = [[0u8; 0x100]; 2];
                        for (cpu, bytes) in [&mut block, &mut looped].into_iter().zip(&mut bytes) {
                            cpu.memory.read(BASE + 0x1a00, bytes).unwrap();
                        }
                        assert_eq!(bytes[0], bytes[1], "{at}");
                        if !state.context.zva {
                            trapped += 1;
                            assert!(looped.taken.is_some(), "{at}: a trap");
                            assert_eq!(bytes[0], [0xa5; 0x100], "{at}");
                        } else if address > BASE {
                            assert_eq!(looped.taken, None, "{at}");
                            assert_eq!(bytes[0][0x40..0x80], [0; 0x40], "{at}");
                            assert_eq!(bytes[0].iter().filter(|b| **b == 0).count(), 0x40);
                        }
                    }
                }
            }
        }
        assert!(inside > 100 && trapped > 20, "{inside} and {trapped}");
    }

    /// Card #3123, G823: `MSR DAIFSet` with every immediate, at EL0, EL1 and
    /// EL2, guarded and not, does in a block what the loop does: PSTATE.DAIF,
    /// or at EL0 the trap that SCTLR.UMA asks. Above EL0 the block goes on,
    /// in compiled code too, and the bits are set at the place of the
    /// instruction: the `MRS DAIF` before it reads the old ones, the one
    /// after it the new ones, and the syscall saves them.
    #[test]
    fn a_daifset_in_a_block_masks_and_traps_as_the_loop_does() {
        use crate::oracle::jitdiff::Runner;
        let mut random = register_random();
        for model in REGISTER_MODELS {
            let top = if model.extensions.contains(Extensions::EL2) {
                2
            } else {
                1
            };
            for (el, round) in (0..=top).flat_map(|el| (0..16u32).map(move |round| (el, round))) {
                let state = register_state(model, el, round.into(), &mut random);
                let immediate = round as u8;
                // msr daifset, #immediate.
                let set = 0xd503_40df | round << 8;
                let at = format!("{} at EL{el}, round {round}", model.name);
                let mut block = cpu(&[set]);
                let mut looped = cpu(&[set]);
                block.replace_state(state.clone());
                looped.replace_state(state.clone());
                block.step().unwrap();
                let field = PstateField::DaifSet;
                looped
                    .trap(BASE, Trap::MsrPstate { field, immediate })
                    .unwrap();
                block.state.retired = 0;
                assert_eq!(block.taken, looped.taken, "{at}");
                assert!(block.state == looped.state, "{at}: the states differ");
                if el == 0 {
                    continue;
                }
                assert_eq!(looped.taken, None, "{at}");
                // mrs x0, daif ; msr daifset ; mrs x1, daif ; b .
                let words = [mrs(0, "DAIF"), set, mrs(1, "DAIF"), 0x1400_0000];
                for runner in [Runner::Jit, Runner::Checked] {
                    let mut cpu = cpu(&words);
                    runner.apply(&mut cpu);
                    cpu.replace_state(state.clone());
                    assert_eq!(cpu.run(100), Stop::Budget, "{at}, {runner:?}");
                    let (old, new) = (u64::from(state.daif), u64::from(state.daif | immediate));
                    assert_eq!(
                        (cpu.state.x(0), cpu.state.x(1)),
                        (old << 6, new << 6),
                        "{at}"
                    );
                    assert_eq!(u64::from(cpu.state.daif), new, "{at}");
                    assert_eq!(
                        cpu.jit_counts().terminal_returns.iter().sum::<u64>(),
                        0,
                        "{at}"
                    );
                }
            }
        }
    }

    /// Card #3123, G822: `DC ZVA` in a loop is one block of compiled code,
    /// which asks the thunk for the first block of a page alone.
    #[test]
    fn compiled_code_clears_the_blocks_of_dc_zva_inline() {
        use crate::oracle::jitdiff::Runner;
        // dc zva, x1 ; add x1, x1, #64 ; subs x2, x2, #1 ; b.ne -12 ; b .
        let words = [
            dc_zva(1),
            0x9101_0021,
            0xf100_0442,
            0x54ff_ffa1,
            0x1400_0000,
        ];
        for runner in Runner::ALL {
            let mut cpu = cpu(&words);
            runner.apply(&mut cpu);
            cpu.memory.write(BASE + 0x1000, &[0xa5; 0x1000]).unwrap();
            cpu.state.set_x(1, BASE + 0x1047);
            cpu.state.set_x(2, 60);
            assert_eq!(cpu.run(400), Stop::Budget, "{runner:?}");
            assert_eq!((cpu.state.x(1), cpu.state.x(2)), (BASE + 0x1f47, 0));
            let mut page = [0u8; 0x1000];
            cpu.memory.read(BASE + 0x1000, &mut page).unwrap();
            for (at, byte) in page.iter().enumerate() {
                let cleared = (0x40..0xf40).contains(&at);
                assert_eq!(
                    *byte,
                    if cleared { 0 } else { 0xa5 },
                    "{runner:?} at {at:#x}"
                );
            }
            assert_eq!(cpu.taken, None);
            let counts = cpu.jit_counts();
            assert_eq!(counts.terminal_served.iter().sum::<u64>(), 0, "{runner:?}");
            assert_eq!(counts.terminal_returns[8], 0, "{runner:?}");
        }
    }

    /// Card #3123, G822: `DC ZVA` on a page that holds translated code still
    /// drops that code, of another page and of the block that runs, also
    /// where compiled code stored to the page before.
    #[test]
    fn a_dc_zva_over_translated_code_drops_it() {
        use crate::oracle::jitdiff::Runner;
        // dc zva, x7 ; mov x8, #20 ; blr x5 ; dc zva, x7 ; subs x8, x8, #1 ;
        // b.ne -12 ; dc zva, x6 ; blr x5.
        let words = [
            dc_zva(7),
            0xd280_0288,
            0xd63f_00a0,
            dc_zva(7),
            0xf100_0508,
            0x54ff_ffa1,
            dc_zva(6),
            0xd63f_00a0,
        ];
        for runner in Runner::ALL {
            let mut cpu = with_vectors(&words);
            runner.apply(&mut cpu);
            // The handler: b .
            handler(&mut cpu, &[0x1400_0000]);
            // add x0, x0, #1 ; ret.
            for (at, word) in [(0x1000, 0x9100_0400u32), (0x1004, 0xd65f_03c0)] {
                cpu.memory.write(BASE + at, &word.to_le_bytes()).unwrap();
            }
            cpu.state.set_x(5, BASE + 0x1000);
            cpu.state.set_x(6, BASE + 0x1020);
            cpu.state.set_x(7, BASE + 0x1c00);
            for _ in 0..200 {
                cpu.run(1000);
                if cpu.exceptions != 0 {
                    break;
                }
            }
            // The words are zero: undefined.
            assert_eq!(cpu.state.x(0), 20, "{runner:?}");
            assert_eq!(
                cpu.state.system.regs[reg::ELR_EL1],
                BASE + 0x1000,
                "{runner:?}"
            );
            assert_eq!(cpu.state.system.regs[reg::ESR_EL1] >> 26, 0, "{runner:?}");
        }
        // The block that runs: its last words are zeroed by its first.
        let mut words = vec![0xd503_201f; 20];
        words[0] = dc_zva(6);
        words[15] = 0x9100_0400;
        words[16] = 0x9100_0400;
        for runner in Runner::ALL {
            let mut cpu = with_vectors(&words);
            runner.apply(&mut cpu);
            // The handler: b .
            handler(&mut cpu, &[0x1400_0000]);
            cpu.state.set_x(6, BASE + 0x40);
            assert_eq!(cpu.run(60), Stop::Budget);
            assert_eq!(cpu.state.x(0), 1, "{runner:?}");
            assert_eq!(
                cpu.state.system.regs[reg::ELR_EL1],
                BASE + 0x40,
                "{runner:?}"
            );
        }
    }

    #[test]
    fn the_registers_that_end_a_block_are_counted_by_name_and_by_who_ran_them() {
        // mrs x3, cntvct_el0 ; msr daif, x1 ; msr daifset, #2 ; mrs of a
        // register of the machine ; b -16.
        const MACHINE: u16 = sysreg::encoding(3, 0, 15, 0, 0);
        let words = [
            mrs(3, "CNTVCT_EL0"),
            msr("DAIF", 1),
            0xd503_42df,
            0xd520_0000 | u32::from(MACHINE) << 5 | 5,
            0x17ff_fffc,
        ];
        let mut cpu = terminal_cpu(&words, Some(true));
        cpu.hooks.register = Some(std::sync::Arc::new(|_, _, _| Some(7)));
        assert_eq!(cpu.run(500), Stop::Budget);
        assert!(cpu.asked().is_none(), "off unless the owner asks");
        cpu.count_registers(true);
        assert_eq!(cpu.run(500), Stop::Budget);
        let lines: Vec<(String, u8, u64, u64)> = cpu
            .asked()
            .unwrap()
            .sorted()
            .into_iter()
            .map(|(what, el, thunk, by_loop)| (what.to_string(), el, thunk, by_loop))
            .collect();
        let of = |name: &str| {
            let line = lines.iter().find(|line| line.0 == name);
            line.unwrap_or_else(|| panic!("{name} in {lines:?}"))
        };
        for name in ["MRS CNTVCT_EL0", "MSR DAIF that unmasks"] {
            let &(_, el, thunk, by_loop) = of(name);
            assert_eq!((el, thunk + by_loop), (1, 100), "{lines:?}");
            assert!(thunk >= 98, "{lines:?}");
        }
        assert_eq!(
            *of("MRS S3_0_C15_C0_0"),
            ("MRS S3_0_C15_C0_0".into(), 1, 0, 100)
        );
        // `MSR DAIFSet` ends no block above EL0 (G823).
        assert_eq!(lines.len(), 3, "{lines:?}");
        // A machine starts a CPU with a new state, and the counts go on.
        cpu.replace_state(cpu.state.clone());
        assert!(cpu.asked().is_some(), "a new state keeps the counts");
        cpu.count_registers(false);
        assert!(cpu.asked().is_none());
    }

    /// Card #3123, G825: an `MSR` of every register, at EL0, EL1 and EL2,
    /// guarded and not, under the bits that trap it clear, set and random,
    /// does in a block what the loop does: the same state or the same
    /// exception. In compiled code the `MSR` of a stored register is made at
    /// its place: the `MRS` before it reads the old value and the one after
    /// it the new one.
    #[test]
    fn an_msr_in_a_block_writes_and_traps_as_the_loop_does() {
        use crate::oracle::jitdiff::Runner;
        let mut random = register_random();
        let mut inside = std::collections::BTreeSet::new();
        for model in REGISTER_MODELS {
            let top = if model.extensions.contains(Extensions::EL2) {
                2
            } else {
                1
            };
            for (el, round) in (0..=top).flat_map(|el| (0..6).map(move |round| (el, round))) {
                let state = register_state(model, el, round, &mut random);
                for encoding in register_encodings() {
                    let write = 0xd500_0000 | u32::from(encoding) << 5 | 3;
                    let at = format!("{encoding:#x} on {} at EL{el}, round {round}", model.name);
                    if stored::target(encoding, state.context).is_none() {
                        // One round of what the loop runs either way.
                        if round > 0 {
                            continue;
                        }
                    } else {
                        inside.insert((el, encoding));
                    }
                    let mut block = cpu(&[write]);
                    let mut looped = cpu(&[write]);
                    for cpu in [&mut block, &mut looped] {
                        cpu.clock = Clock::Manual(77);
                        cpu.replace_state(state.clone());
                    }
                    block.step().unwrap();
                    looped.trap(BASE, Trap::Msr { encoding, rt: 3 }).unwrap();
                    block.state.retired = 0;
                    assert_eq!(block.taken, looped.taken, "{at}");
                    assert!(block.state == looped.state, "{at}: the states differ");
                    if stored::target(encoding, state.context).is_none() {
                        continue;
                    }
                    assert_eq!(looped.taken, None, "{at}: a trap");
                    // mrs x0 ; msr of x3 ; mrs x1 ; msr of xzr ; mrs x2 ; b .
                    let read = 0xd520_0000 | u32::from(encoding) << 5;
                    // Two rounds in compiled code, which takes its time to make.
                    if round > 1 || stored::source(encoding, state.context).is_none() {
                        continue;
                    }
                    let words = [read, write, read | 1, write | 31, read | 2, 0x1400_0000];
                    let mut ends = Vec::new();
                    for runner in Runner::ALL {
                        let mut cpu = cpu(&words);
                        runner.apply(&mut cpu);
                        cpu.replace_state(state.clone());
                        assert_eq!(cpu.run(60), Stop::Budget, "{at}, {runner:?}");
                        assert_eq!(cpu.taken, None, "{at}, {runner:?}");
                        assert_eq!(cpu.jit_counts().terminal_returns.iter().sum::<u64>(), 0);
                        ends.push(cpu.state.clone());
                    }
                    assert!(
                        ends[0] == ends[1] && ends[1] == ends[2],
                        "{at}: the ends differ"
                    );
                    let after = looped.trap(looped.state.pc(), Trap::Mrs { encoding, rt: 4 });
                    after.unwrap();
                    assert_eq!(ends[0].x(1), looped.state.x(4), "{at}");
                }
            }
        }
        let has = |el, name| inside.contains(&(el, sysreg::ROWS[sysreg::index(name)].encoding));
        for name in [
            "TPIDR_EL0",
            "TPIDR_EL1",
            "SP_EL0",
            "ELR_EL1",
            "SPSR_EL1",
            "ESR_EL1",
        ] {
            assert!(has(2, name) && has(1, name), "{name}");
        }
        assert!(has(0, "TPIDR_EL0") && !has(0, "TPIDRRO_EL0"));
        // The registers of a guarded bank (card #3784), and not those that
        // the rights of a page or a lock follow from.
        use crate::gxf;
        for encoding in [gxf::ELR_GL1, gxf::SPSR_GL1, gxf::ASPSR_GL1, gxf::TPIDR_GL2] {
            assert!(inside.contains(&(2, encoding)), "{encoding:#x}");
        }
        for encoding in [
            gxf::SPRR_CONFIG_EL1,
            gxf::GXF_CONFIG_EL1,
            gxf::SPRR_PERM_EL0,
            gxf::SPRR_PERM_EL1,
            gxf::SPRR_UMPRR_EL1,
        ] {
            assert!(
                (0..3).all(|el| !inside.contains(&(el, encoding))),
                "{encoding:#x}"
            );
        }
        // What a translation, a context or an interrupt follows from.
        for name in [
            "TTBR0_EL1",
            "SCTLR_EL1",
            "TCR_EL1",
            "DAIF",
            "CPACR_EL1",
            "VBAR_EL1",
        ] {
            assert!(!has(1, name) && !has(2, name), "{name}");
        }
    }

    /// Card #3123, G826: `MSR SPSel, #imm` at EL0, EL1 and EL2, guarded and
    /// not, does in a block what the loop does.
    #[test]
    fn an_msr_of_spsel_in_a_block_does_what_the_loop_does() {
        let mut random = register_random();
        for model in REGISTER_MODELS {
            let top = if model.extensions.contains(Extensions::EL2) {
                2
            } else {
                1
            };
            for (el, round) in (0..=top).flat_map(|el| (0..6u32).map(move |round| (el, round))) {
                let state = register_state(model, el, round.into(), &mut random);
                let immediate = round as u8;
                let word = 0xd500_40bf | round << 8;
                let at = format!("{} at EL{el}, round {round}", model.name);
                let mut block = cpu(&[word]);
                let mut looped = cpu(&[word]);
                block.replace_state(state.clone());
                looped.replace_state(state);
                block.step().unwrap();
                let field = PstateField::SpSel;
                looped
                    .trap(BASE, Trap::MsrPstate { field, immediate })
                    .unwrap();
                block.state.retired = 0;
                assert_eq!(block.taken, looped.taken, "{at}");
                assert_eq!(block.taken.is_some(), el == 0, "{at}");
                assert!(block.state == looped.state, "{at}: the states differ");
            }
        }
    }

    /// Card #3123, G826: compiled code goes on over the change of PSTATE.SP
    /// into the block of the other context and names the right stack
    /// pointer there. A conditional branch before the `MSR` in the same
    /// block, a side exit of it, leaves in the context of before.
    #[test]
    fn compiled_code_goes_on_over_a_change_of_the_stack_pointer() {
        use crate::oracle::jitdiff::Runner;
        let words = [
            0xf100_04a5, // subs x5, x5, #1
            0x5400_0080, // b.eq +16: past the first msr, with SP of the level
            0xd500_40bf, // msr spsel, #0
            0x9100_43ff, // add sp, sp, #16: SP_EL0
            0xd500_41bf, // msr spsel, #1
            0x9100_83ff, // add sp, sp, #32: the SP of the level
            0xd538_4202, // mrs x2, spsel
            0x17ff_fff9, // b -28
        ];
        for el in [1, 2] {
            let mut state = State::reset_as(BASE, &sysreg::V8_5_EL2);
            state.context.el = el;
            state.set_x(5, 300);
            state.slots[slot::SP_EL0] = 0x1000;
            state.slots[slot::SP_EL1] = 0x2_0000;
            state.slots[slot::SP_EL2] = 0x4_0000;
            state.refresh();
            // 299 rounds of 8, the round that skips three, 100 rounds of 8.
            let count = 299 * 8 + 5 + 800;
            let mut ends = Vec::new();
            for runner in Runner::ALL {
                let mut cpu = cpu(&words);
                runner.apply(&mut cpu);
                cpu.replace_state(state.clone());
                assert_eq!(cpu.run(count), Stop::Budget, "EL{el}, {runner:?}");
                let slots = &cpu.state.slots;
                let own = if el == 1 { slot::SP_EL1 } else { slot::SP_EL2 };
                assert_eq!(slots[slot::SP_EL0], 0x1000 + 16 * 399, "EL{el}, {runner:?}");
                assert_eq!(
                    slots[own],
                    state.slots[own] + 32 * 400,
                    "EL{el}, {runner:?}"
                );
                assert_eq!(
                    (cpu.state.x(2), cpu.state.pc()),
                    (1, BASE),
                    "EL{el}, {runner:?}"
                );
                let counts = cpu.jit_counts();
                let left: u64 = counts.terminal_returns.iter().sum();
                let served: u64 = counts.terminal_served.iter().sum();
                assert_eq!((left, served), (0, 0), "EL{el}, {runner:?}");
                ends.push(cpu.state.clone());
            }
            assert!(ends.windows(2).all(|two| two[0] == two[1]), "EL{el}");
        }
    }

    /// Card #3123, G826: compiled code reads `APCTL_EL1` from the state once
    /// the machine served it, takes the value of the last write, and asks
    /// the machine again in a new state. EL0 and a guest under EL2 ask it
    /// each time.
    #[test]
    fn compiled_code_reads_apctl_from_the_state_once_the_machine_served_it() {
        use std::sync::atomic::AtomicU64;
        let register = 0xd500_0000 | u32::from(stored::APCTL) << 5;
        // mrs x3 ; b -4.
        let read = [register | 1 << 21 | 3, 0x17ff_ffff];
        for (el, own) in [(2, true), (1, false)] {
            let value = std::sync::Arc::new(AtomicU64::new(12));
            let asked = std::sync::Arc::new(AtomicU64::new(0));
            let mut state = State::reset_at_el2(BASE, &sysreg::V8_5_EL2);
            state.context.el = el;
            state.system.regs[reg::HCR_EL2] = sysreg::HCR_E2H | sysreg::HCR_RW;
            state.refresh();
            let mut cpu = terminal_cpu(&read, Some(true));
            cpu.replace_state(state.clone());
            let (held, count) = (value.clone(), asked.clone());
            cpu.hooks.register = Some(std::sync::Arc::new(move |state, encoding, write| {
                assert_eq!(encoding, stored::APCTL);
                count.fetch_add(1, Ordering::Relaxed);
                if let Some(write) = write {
                    held.store(write, Ordering::Relaxed);
                }
                state.set_apctl(held.load(Ordering::Relaxed));
                Some(state.apctl)
            }));
            cpu.hooks.thunk_reads = &[stored::APCTL];
            assert_eq!(cpu.run(400), Stop::Budget);
            assert_eq!(cpu.state.x(3), 12);
            let reads = asked.load(Ordering::Relaxed);
            assert_eq!(reads, if own { 1 } else { 200 }, "EL{el}");
            // A write goes to the machine, and the next read sees it.
            cpu.state.set_x(4, 33);
            cpu.trap(
                BASE,
                Trap::Msr {
                    encoding: stored::APCTL,
                    rt: 4,
                },
            )
            .unwrap();
            cpu.state.set_pc(BASE);
            assert_eq!(cpu.run(400), Stop::Budget);
            assert_eq!(cpu.state.x(3), 33, "EL{el}");
            // A new state holds no value: the machine has another one now.
            value.store(5, Ordering::Relaxed);
            cpu.replace_state(state);
            assert_eq!(cpu.run(400), Stop::Budget);
            assert_eq!(cpu.state.x(3), 5, "EL{el}");
        }
    }

    /// Card #3784: the thunk makes the write of a register of
    /// `Hooks::thunk_writes`, and the loop any other, with the same state and
    /// the same exception: where the hook has no answer at EL0, and under
    /// HCR_EL2.TIDCP in a guest. A write that raises the FIQ line of its own
    /// CPU is followed by the interrupt, before the next instruction.
    #[test]
    fn the_thunk_writes_the_registers_that_the_machine_names_and_looks_for_an_interrupt() {
        use std::sync::{Arc, atomic::AtomicU64};
        const NAMED: u16 = sysreg::encoding(3, 0, 15, 0, 0);
        let write = |rt| 0xd500_0000 | u32::from(NAMED) << 5 | rt;
        // add x3, x3, #1 ; msr named, x3 ; add x4, x4, #1 ; b -12.
        let words = [0x9100_0463, write(3), 0x9100_0484, 0x17ff_fffd];
        // The level, TIDCP, whether the writes are made, and the value whose
        // write raises the line.
        for (el, tidcp, made, raises) in [
            (2, true, true, None),
            (1, false, true, None),
            (1, true, false, None),
            (0, false, false, None),
            (2, false, true, Some(60)),
            (1, false, true, Some(60)),
        ] {
            let mut ends = Vec::new();
            for thunk_writes in [&[] as &'static [u16], &[NAMED]] {
                let at = format!("EL{el}, TIDCP {tidcp}, raises {raises:?}, {thunk_writes:?}");
                let mut cpu = terminal_cpu(&words, Some(true));
                let mut state = State::reset_at_el2(BASE, &sysreg::V8_5_EL2);
                state.context.el = el;
                state.daif = 0;
                state.set_x(3, 0);
                state.set_x(4, 0);
                state.system.regs[reg::HCR_EL2] = sysreg::HCR_E2H
                    | sysreg::HCR_RW
                    | if tidcp { sysreg::HCR_TIDCP } else { 0 }
                    // EL2 takes no interrupt that is not its own.
                    | if el == 2 { sysreg::HCR_FMO } else { 0 };
                for vbar in [reg::VBAR_EL1, reg::VBAR_EL2] {
                    state.system.regs[vbar] = VECTORS;
                }
                state.refresh();
                cpu.replace_state(state);
                for offset in (0..0x800).step_by(0x80) {
                    let stay = 0x1400_0000u32.to_le_bytes();
                    cpu.memory.write(VECTORS + offset, &stay).unwrap();
                }
                let lines = Arc::new(Lines::default());
                cpu.lines = Some(lines.clone());
                let written = Arc::new(AtomicU64::new(0));
                let (held, line) = (written.clone(), lines.clone());
                cpu.hooks.register = Some(Arc::new(move |state, encoding, write| {
                    assert_eq!(encoding, NAMED);
                    let value = write.expect("a write");
                    (state.context.el != 0).then(|| {
                        held.store(value, Ordering::Relaxed);
                        if Some(value) == raises {
                            line.fiq.store(true, Ordering::Release);
                        }
                        0
                    })
                }));
                cpu.hooks.thunk_writes = thunk_writes;
                cpu.count_registers(true);
                assert_eq!(cpu.run(400), Stop::Budget, "{at}");
                let (thunk, by_loop) = cpu
                    .asked()
                    .unwrap()
                    .sorted()
                    .iter()
                    .fold((0, 0), |sum, line| (sum.0 + line.2, sum.1 + line.3));
                let count = if !made { 1 } else { raises.unwrap_or(100) };
                assert_eq!(thunk + by_loop, count, "{at}");
                let served = made && !thunk_writes.is_empty();
                assert_eq!(thunk > 0, served, "{at}");
                assert!(!served || thunk + 2 >= count, "{at}: {thunk}");
                let (last, after) = match (made, raises) {
                    (false, _) => (0, 0),
                    (true, None) => (100, 100),
                    // The instruction after the write did not run.
                    (true, Some(value)) => (value, value - 1),
                };
                assert_eq!(written.load(Ordering::Relaxed), last, "{at}");
                assert_eq!(cpu.state.x(4), after, "{at}");
                assert_eq!(cpu.exceptions, u64::from(!made || raises.is_some()), "{at}");
                cpu.state.retired = 0;
                ends.push(cpu.state.clone());
            }
            assert!(
                ends[0] == ends[1],
                "EL{el}, TIDCP {tidcp}, {raises:?}: the ends differ"
            );
        }
    }

    /// Card #3784: a write and a read of every register of SPRR and GXF, at
    /// EL0, EL1 and EL2, guarded and not, with SPRR, GXF and the lock bits
    /// clear, set and random, leave the same state, the same controls of the
    /// MMU and the same count of exceptions in the interpreter, in the loop
    /// after compiled code, and in compiled code with its thunk. There no
    /// access that is defined goes to the loop but the first ones.
    #[test]
    fn compiled_code_reads_and_writes_the_registers_of_sprr_and_gxf_as_the_loop_does() {
        use crate::gxf;
        let model = &sysreg::APPLE_M1_ICESTORM;
        let mut random = register_random();
        let (mut thunk, mut inline, mut undefined) = (0, 0, 0);
        for (el, round) in (0..=2).flat_map(|el| (0..8).map(move |round| (el, round))) {
            let mut state = register_state(model, el, round, &mut random);
            for vbar in [reg::VBAR_EL1, reg::VBAR_EL2] {
                state.system.regs[vbar] = VECTORS;
            }
            state.gxf.banks.iter_mut().for_each(|b| b.vbar = VECTORS);
            // No lock, every lock, and what `register_state` gave.
            match round % 3 {
                0 => state.gxf.sprr_config &= gxf::config::EN,
                1 => state.gxf.sprr_config |= gxf::config::MASK & !gxf::config::EN,
                _ => {}
            }
            state.refresh();
            for (name, encoding) in gxf::REGISTERS {
                let at = format!("{name} at EL{el}, round {round}");
                let write = 0xd500_0000 | u32::from(encoding) << 5;
                let read = write | 1 << 21;
                // msr of x3 ; mrs x4 ; msr of x5 ; mrs x6 ; b -16.
                let words = [write | 3, read | 4, write | 5, read | 6, 0x17ff_fffc];
                let mut ends = Vec::new();
                for terminal in [None, Some(false), Some(true)] {
                    let mut cpu = terminal_cpu(&words, terminal);
                    cpu.replace_state(state.clone());
                    handler(&mut cpu, &[0x1400_0000]);
                    cpu.count_registers(true);
                    assert_eq!(cpu.run(500), Stop::Budget, "{at}");
                    if terminal == Some(true) && cpu.exceptions == 0 {
                        let lines = cpu.asked().unwrap().sorted();
                        let sum = |by_loop: bool| -> u64 {
                            let of = |l: &(What, u8, u64, u64)| if by_loop { l.3 } else { l.2 };
                            lines.iter().map(of).sum()
                        };
                        assert!(sum(true) <= 8, "{at}: {lines:?}");
                        thunk += u32::from(sum(false) > 100);
                        inline += u32::from(lines.is_empty());
                    }
                    undefined += u32::from(cpu.exceptions != 0);
                    cpu.state.retired = 0;
                    let controls = *cpu.side.mmu.controls();
                    ends.push((cpu.state.clone(), controls, cpu.exceptions));
                }
                assert!(ends[0] == ends[1], "{at}: the loop differs");
                assert!(ends[0] == ends[2], "{at}: compiled code differs");
            }
        }
        assert!(
            thunk > 50 && inline > 100 && undefined > 100,
            "{thunk}, {inline}, {undefined}"
        );
    }

    /// Card #3123, G824: the thunk asks the hook of the machine for a
    /// register of `Hooks::thunk_reads`, and the loop for any other, with the
    /// same values and the same exception: the hook that has no answer at
    /// EL0, and HCR_EL2.TIDCP that traps the register of a guest at EL1.
    #[test]
    fn the_thunk_reads_the_registers_that_the_machine_names() {
        const NAMED: u16 = sysreg::encoding(3, 0, 15, 0, 0);
        const OTHER: u16 = sysreg::encoding(3, 0, 15, 0, 1);
        let read = |encoding: u16, rt| 0xd520_0000 | u32::from(encoding) << 5 | rt;
        // mrs x3, named ; mrs x4, other ; b -8 ; a handler of the same.
        let words = [read(NAMED, 3), read(OTHER, 4), 0x17ff_fffe];
        // The level, whether TIDCP is set, and whether the reads are made.
        for (el, tidcp, made) in [
            (2, true, true),
            (1, false, true),
            (1, true, false),
            (0, false, false),
        ] {
            let mut ends = Vec::new();
            for thunk_reads in [&[] as &'static [u16], &[NAMED]] {
                let mut cpu = terminal_cpu(&words, Some(true));
                let mut state = State::reset_at_el2(BASE, &sysreg::V8_5_EL2);
                state.context.el = el;
                state.system.regs[reg::HCR_EL2] =
                    sysreg::HCR_E2H | sysreg::HCR_RW | if tidcp { sysreg::HCR_TIDCP } else { 0 };
                for vbar in [reg::VBAR_EL1, reg::VBAR_EL2] {
                    state.system.regs[vbar] = VECTORS;
                }
                state.refresh();
                cpu.replace_state(state);
                handler(&mut cpu, &[0x1400_0000]);
                cpu.hooks.register = Some(std::sync::Arc::new(|state, encoding, write| {
                    assert_eq!(write, None);
                    (state.context.el != 0).then(|| u64::from(encoding) + 1)
                }));
                cpu.hooks.thunk_reads = thunk_reads;
                cpu.count_registers(true);
                assert_eq!(cpu.run(300), Stop::Budget);
                let sum = |by_loop: bool, name: &str| {
                    let lines = cpu.asked().unwrap().sorted();
                    let lines = lines
                        .iter()
                        .filter(|line| line.0.to_string().contains(name));
                    lines
                        .map(|line| if by_loop { line.3 } else { line.2 })
                        .sum::<u64>()
                };
                let named = (sum(false, "C15_C0_0"), sum(true, "C15_C0_0"));
                let other = (sum(false, "C15_C0_1"), sum(true, "C15_C0_1"));
                let at = format!("EL{el}, TIDCP {tidcp}, {thunk_reads:?}: {named:?} {other:?}");
                if made {
                    assert_eq!(other, (0, 100), "{at}");
                    assert_eq!(named.0 + named.1, 100, "{at}");
                    assert_eq!(named.0 >= 98, !thunk_reads.is_empty(), "{at}");
                    assert_eq!(
                        (cpu.state.x(3), cpu.state.x(4)),
                        (u64::from(NAMED) + 1, u64::from(OTHER) + 1)
                    );
                } else {
                    assert_eq!((named, cpu.exceptions), ((0, 1), 1), "{at}");
                }
                cpu.state.retired = 0;
                ends.push((cpu.state.clone(), cpu.instructions, cpu.exceptions));
            }
            assert!(ends[0] == ends[1], "EL{el}, TIDCP {tidcp}: the ends differ");
        }
    }

    #[test]
    fn a_machine_adds_registers_and_instructions_through_the_hooks() {
        // S3_0_C15_C0_0: IMPLEMENTATION DEFINED, no row.
        const ENCODING: u16 = sysreg::encoding(3, 0, 15, 0, 0);
        fn register(state: &mut State, encoding: u16, write: Option<u64>) -> Option<u64> {
            if encoding != ENCODING {
                return None;
            }
            if let Some(value) = write {
                state.set_x(9, value + 1);
            }
            Some(0x1234)
        }
        fn instruction(state: &mut State, word: u32) -> bool {
            state.set_x(10, word.into());
            word == 0x0020_1234
        }
        let read = 0xd520_0000 | u32::from(ENCODING) << 5 | 3;
        let write = 0xd500_0000 | u32::from(ENCODING) << 5 | 4;
        let other = read + (1 << 5);
        let words = [read, write, 0x0020_1234, other, 0x0020_9999];
        let mut cpu = with_vectors(&words);
        cpu.hooks.register = Some(std::sync::Arc::new(register));
        cpu.hooks.instruction = Some(instruction);
        cpu.state.set_x(4, 41);
        assert_eq!(cpu.run(3), Stop::Budget);
        assert_eq!(cpu.taken, None);
        assert_eq!((cpu.state.x(3), cpu.state.x(9)), (0x1234, 42));
        assert_eq!(cpu.state.x(10), 0x0020_1234);
        assert_eq!(cpu.state.pc(), BASE + 12);
        // What the machine does not claim is undefined and is in the log.
        cpu.step().unwrap();
        assert_eq!(
            cpu.taken,
            sync(Exception::Undefined, BASE + 12, VECTORS + 0x200)
        );
        cpu.state.set_pc(BASE + 16);
        cpu.step().unwrap();
        assert_eq!(
            cpu.unknown
                .iter()
                .map(Unknown::to_string)
                .collect::<Vec<_>>(),
            vec![
                "undefined instruction 00209999".to_string(),
                "read of the system register S3_0_C15_C0_1, which this CPU does not have"
                    .to_string(),
            ]
        );
        // Without hooks the first word is undefined too.
        let mut cpu = with_vectors(&words);
        cpu.step().unwrap();
        assert_eq!(cpu.taken, sync(Exception::Undefined, BASE, VECTORS + 0x200));
    }

    #[test]
    fn a_write_to_the_memory_drops_the_translated_blocks() {
        // K6 of 3e DESIGN.md: on every runner.
        for runner in crate::oracle::jitdiff::Runner::ALL {
            let mut cpu = cpu(&[0x9100_0400, 0x1400_0000]);
            runner.apply(&mut cpu);
            assert_eq!(cpu.run(1), Stop::Budget);
            assert_eq!(cpu.state.x(0), 1);
            // add x0, x0, #2 in place of add x0, x0, #1.
            cpu.memory
                .write(BASE, &0x9100_0800u32.to_le_bytes())
                .unwrap();
            cpu.state.set_pc(BASE);
            assert_eq!(cpu.run(1), Stop::Budget);
            assert_eq!(cpu.state.x(0), 3, "{runner:?}");
        }
    }

    #[test]
    fn another_memory_under_the_cpu_drops_the_host_pages_of_the_old_one() {
        // ldr x1, [x0] ; str x1, [x0, #8] ; hvc #0
        let mut cpu = cpu(&[0xf940_0001, 0xf900_0401, HVC_0]);
        cpu.state.set_x(0, BASE + 0x1800);
        cpu.memory
            .write(BASE + 0x1800, &7u64.to_le_bytes())
            .unwrap();
        assert!(matches!(cpu.run(10), Stop::Hypercall { .. }));
        assert_eq!(cpu.state.x(1), 7);
        // The store went straight into the page: the bytes are there, and no
        // code is in that page, so it moved no stamp.
        let mut bytes = [0u8; 8];
        cpu.memory.read(BASE + 0x1808, &mut bytes).unwrap();
        assert_eq!(u64::from_le_bytes(bytes), 7);
        let mut data = cpu.memory.bytes().to_vec();
        data[0x1800..0x1808].copy_from_slice(&9u64.to_le_bytes());
        cpu.memory = FlatMemory::new(BASE, data);
        cpu.state.set_pc(BASE);
        assert!(matches!(cpu.run(10), Stop::Hypercall { .. }));
        assert_eq!(cpu.state.x(1), 9);
        cpu.memory.read(BASE + 0x1808, &mut bytes).unwrap();
        assert_eq!(u64::from_le_bytes(bytes), 9);
    }

    #[test]
    fn scalar_fp_runs_through_the_helpers_and_collects_its_exceptions() {
        use crate::helpers::fp::fpsr;
        // fadd d0, d1, d2 ; fdiv d3, d1, d4 ; fcvtzs w5, d0 ; fcmp d1, d2
        let mut cpu = cpu(&[0x1e62_2820, 0x1e64_1823, 0x1e78_0005, 0x1e62_2020]);
        cpu.state.set_v(0, u128::MAX);
        cpu.state
            .set_v(1, u128::from(1.5f64.to_bits()) | 0xdead << 64);
        cpu.state.set_v(2, u128::from(2.25f64.to_bits()));
        cpu.state.set_v(3, u128::MAX);
        cpu.state.set_x(5, u64::MAX);
        cpu.state.enable_fp();
        assert_eq!(cpu.run(4), Stop::Budget);
        // A scalar result clears the register above it.
        assert_eq!(cpu.state.v(0), u128::from(3.75f64.to_bits()));
        assert_eq!(cpu.state.v(3), u128::from(f64::INFINITY.to_bits()));
        assert_eq!(cpu.state.x(5), 3);
        // 1.5 < 2.25: N.
        assert_eq!(cpu.state.nzcv(), 0b1000);
        // A division by zero, then an inexact conversion. The bits stay.
        assert_eq!(cpu.state.fpsr(), u32::from(fpsr::DZC | fpsr::IXC));
        // Stepping gives the same.
        let mut step = self::cpu(&[0x1e62_2820, 0x1e64_1823, 0x1e78_0005, 0x1e62_2020]);
        step.state.set_v(0, u128::MAX);
        step.state
            .set_v(1, u128::from(1.5f64.to_bits()) | 0xdead << 64);
        step.state.set_v(2, u128::from(2.25f64.to_bits()));
        step.state.set_v(3, u128::MAX);
        step.state.set_x(5, u64::MAX);
        step.state.enable_fp();
        for _ in 0..4 {
            step.step().unwrap();
        }
        assert_eq!(step.state, cpu.state);
    }

    #[test]
    fn the_rounding_mode_of_fpcr_reaches_the_helpers() {
        // fdiv s0, s1, s2: 1 / 3 in each of the four modes.
        for (mode, expected) in [
            (0u32, 0x3eaa_aaabu32),
            (1, 0x3eaa_aaab),
            (2, 0x3eaa_aaaa),
            (3, 0x3eaa_aaaa),
        ] {
            let mut cpu = cpu(&[0x1e22_1820]);
            cpu.state.set_v(1, u128::from(1.0f32.to_bits()));
            cpu.state.set_v(2, u128::from(3.0f32.to_bits()));
            cpu.state.set_fpcr(mode << 22);
            cpu.state.enable_fp();
            cpu.step().unwrap();
            assert_eq!(cpu.state.v(0), u128::from(expected), "mode {mode}");
            assert_eq!(cpu.state.fpsr(), 0x10);
            assert_eq!(cpu.state.fpcr(), mode << 22);
        }
    }

    fn bump(context: &mut dyn std::any::Any, args: &[u128], results: &mut [u128]) {
        let state = context
            .downcast_mut::<State>()
            .expect("the context of an aarch64 helper is the state");
        state.daif ^= 0xf;
        results[0] = args[0] + args[1];
    }

    static BUMP: vmlab_hv_tcg_ir::native::Helper = vmlab_hv_tcg_ir::native::Helper {
        name: "bump",
        args: 2,
        results: 1,
        effects: vmlab_hv_tcg_ir::native::Effects::WRITES_STATE,
        function: HelperFn::Ordered(bump),
    };

    #[test]
    fn an_ordered_helper_runs_once_at_its_place_with_the_state() {
        use crate::state::REGISTER_FILE;
        use vmlab_hv_tcg_ir::native::regfile::Writeback;
        use vmlab_hv_tcg_ir::native::{Binary, HelperRef};
        let ty = ScalarType::Bits(64);
        let mut block: BlockOf<A64Exit> = BlockOf::default();
        let x0 = REGISTER_FILE.read(&mut block.graph, slot::X0);
        let x1 = REGISTER_FILE.read(&mut block.graph, slot::X0 + 1);
        // x2 = bump(x0 + x1, x1), and nothing reads the result of a second call.
        let sum = block.graph.binary(ty, Binary::Add, x0, x1).unwrap();
        let first = block.graph.effect(0, ty);
        let second = block.graph.effect(1, ty);
        for (args, result) in [(vec![sum, x1], first), (vec![x0, x0], second)] {
            block.events.push(Event::Call {
                helper: HelperRef(&BUMP),
                args,
                results: vec![result],
            });
        }
        let next = block.graph.constant(ty, 0x4000_0004);
        let exit = block.exit(A64Exit {
            writeback: Writeback {
                writes: vec![(slot::X0 + 2, first)],
            },
            next: A64Next::Pc(next),
            completed: 1,
        });
        block.events.push(Event::Exit(exit));
        let context = State::reset(0).context;
        let mut compiled = compile(0x4000_0000, context, 1, block, None).unwrap();
        let mut state = State::reset(0x4000_0000);
        state.set_x(0, 5);
        state.set_x(1, 7);
        let mut memory = FlatMemory::new(0x4000_0000, vec![0; 16]);
        let mut side = Side::new(&state);
        let (count, halt) = compiled.run(&mut state, &mut memory, &mut side);
        assert!(count == 1 && halt.is_none());
        assert_eq!(state.x(2), 19);
        assert_eq!(state.pc(), 0x4000_0004);
        // Both calls ran: the masks were flipped twice.
        assert_eq!(state.daif, 0xf);
        // An ordered call of a pure helper is refused.
        let mut block: BlockOf<A64Exit> = BlockOf::default();
        let x0 = REGISTER_FILE.read(&mut block.graph, slot::X0);
        let result = block.graph.effect(0, ty);
        block.events.push(Event::Call {
            helper: HelperRef(&crate::helpers::fp::FP_UNARY),
            args: vec![x0],
            results: vec![result],
        });
        let next = block.graph.constant(ty, 0);
        let exit = block.exit(A64Exit {
            writeback: Writeback::default(),
            next: A64Next::Pc(next),
            completed: 1,
        });
        block.events.push(Event::Exit(exit));
        assert!(matches!(
            compile(0, context, 1, block, None),
            Err(Stop::Host(_))
        ));
    }

    #[test]
    fn a_block_is_one_page_at_most_and_sixty_four_instructions() {
        // Fill two pages with add x0, x0, #1.
        let words = vec![0x9100_0400u32; 0x800];
        let mut cpu = cpu(&words);
        assert_eq!(cpu.run(0x800), Stop::Budget);
        assert_eq!(cpu.state.x(0), 0x800);
        assert_eq!(cpu.translations, u64::from(0x800 / BLOCK_INSTRUCTIONS));
        assert_eq!(cpu.state.pc(), BASE + 0x2000);
        // The memory ends there: an instruction abort.
        assert_eq!(cpu.run(1), Stop::Budget);
        assert_eq!(
            cpu.taken.map(|taken| (taken.cause, taken.from)),
            Some((
                Cause::Exception(Exception::InstructionAbort(exception::EXTERNAL)),
                BASE + 0x2000
            ))
        );
    }

    /// The flags of `a + b + carry` in `width` bits, from the definitions of
    /// N, Z, C and V, as the bits 3 to 0.
    fn sum_flags(width: u32, a: u64, b: u64, carry: bool) -> u8 {
        let mask = if width == 64 {
            u64::MAX
        } else {
            u64::from(u32::MAX)
        };
        let (a, b) = (a & mask, b & mask);
        let result = a.wrapping_add(b).wrapping_add(u64::from(carry)) & mask;
        let sign = |value: u64| -> i128 {
            if width == 64 {
                i128::from(value as i64)
            } else {
                i128::from(value as u32 as i32)
            }
        };
        let n = result >> (width - 1) & 1 == 1;
        let c = u128::from(a) + u128::from(b) + u128::from(carry) != u128::from(result);
        let v = sign(a) + sign(b) + i128::from(carry) != sign(result);
        u8::from(n) << 3 | u8::from(result == 0) << 2 | u8::from(c) << 1 | u8::from(v)
    }

    #[test]
    fn every_condition_reads_the_lazy_flags_inside_and_after_their_block() {
        // msr nzcv, x12 ; <setter> ; csinc x2, xzr, xzr, cond ; b +4 ;
        // csinc x3, xzr, xzr, cond ; b . The first csinc reads the flags of the
        // block, the second the flag slots.
        const VALUES: [u64; 8] = [
            0,
            1,
            0x7fff_ffff,
            0x8000_0000,
            0xffff_ffff,
            0x7fff_ffff_ffff_ffff,
            0x8000_0000_0000_0000,
            u64::MAX,
        ];
        let ccmp =
            |sf: u32, cond: u32, nzcv: u32| sf << 31 | 0x7a40_0000 | 1 << 16 | cond << 12 | nzcv;
        let mut case = 0u32;
        for width in [32u32, 64] {
            let sf = u32::from(width == 64);
            // (encoding with rd 9, rn 0 and rm 1, its flags).
            type Setter = (u32, fn(u32, u64, u64, u8) -> u8);
            let setters: [Setter; 6] = [
                (sf << 31 | 0x6b00_0009 | 1 << 16, |w, a, b, _| {
                    sum_flags(w, a, !b, true)
                }),
                (sf << 31 | 0x2b00_0009 | 1 << 16, |w, a, b, _| {
                    sum_flags(w, a, b, false)
                }),
                (sf << 31 | 0x6a00_0009 | 1 << 16, |w, a, b, _| {
                    let mask = if w == 64 {
                        u64::MAX
                    } else {
                        u64::from(u32::MAX)
                    };
                    let result = a & b & mask;
                    u8::from(result >> (w - 1) & 1 == 1) << 3 | u8::from(result == 0) << 2
                }),
                (sf << 31 | 0x3a00_0009 | 1 << 16, |w, a, b, before| {
                    sum_flags(w, a, b, before & 2 != 0)
                }),
                (sf << 31 | 0x7a00_0009 | 1 << 16, |w, a, b, before| {
                    sum_flags(w, a, !b, before & 2 != 0)
                }),
                (0, |_, _, _, _| 0),
            ];
            for (index, (encoding, flags)) in setters.iter().enumerate() {
                for &a in &VALUES {
                    for &b in &VALUES {
                        for cond in 0..16u32 {
                            case += 1;
                            let before = (case % 16) as u8;
                            // The last setter is a ccmp on a condition of
                            // the flags before it.
                            let (encoding, expected) = if index == 5 {
                                let on = case / 16 % 16;
                                let given = case / 7 % 16;
                                let expected = if flags::holds(on as u8, before) {
                                    sum_flags(width, a, !b, true)
                                } else {
                                    given as u8
                                };
                                (ccmp(sf, on, given), expected)
                            } else {
                                (*encoding, flags(width, a, b, before))
                            };
                            let csinc = |rd: u32| 0x9a9f_07e0 | cond << 12 | rd;
                            let mut cpu = cpu(&[
                                0xd51b_420c,
                                encoding,
                                csinc(2),
                                0x1400_0001,
                                csinc(3),
                                0x1400_0000,
                            ]);
                            cpu.state.set_x(0, a);
                            cpu.state.set_x(1, b);
                            cpu.state.set_x(12, u64::from(before) << 28);
                            assert_eq!(cpu.run(6), Stop::Budget);
                            let what = format!(
                                "{encoding:#010x} {a:#x} {b:#x} cond {cond} flags {before:04b}"
                            );
                            assert_eq!(cpu.state.nzcv(), expected, "{what}");
                            let holds = u64::from(!flags::holds(cond as u8, expected));
                            assert_eq!(cpu.state.x(2), holds, "in the block: {what}");
                            assert_eq!(cpu.state.x(3), holds, "after the block: {what}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn mrs_nzcv_reads_the_lazy_flags() {
        // subs x9, x0, x1 ; mrs x2, nzcv ; b +4 ; mrs x3, nzcv
        let mut cpu = cpu(&[0xeb01_0009, 0xd53b_4202, 0x1400_0001, 0xd53b_4203]);
        cpu.state.set_x(0, 1);
        cpu.state.set_x(1, 2);
        assert_eq!(cpu.run(4), Stop::Budget);
        assert_eq!(cpu.state.x(2), 0x8000_0000);
        assert_eq!(cpu.state.x(3), 0x8000_0000);
    }

    /// Card #1217: the budget of a run of compiled code on a machine CPU is
    /// half of what the measured speed runs up to the deadline of its timer,
    /// between `CHAIN_NEAR` and `CHAIN_SLICE`, and `CHAIN_SLICE` without a
    /// deadline.
    #[test]
    fn a_run_of_compiled_code_ends_before_the_deadline_of_the_timer() {
        // No deadline: the most, which bounds only a lost kick.
        assert_eq!(chain_budget(None, 0), CHAIN_SLICE);
        assert_eq!(chain_budget(None, 4096), CHAIN_SLICE);
        // No speed measured yet: the slice of every run before #1217.
        assert_eq!(chain_budget(Some(1_000_000), 0), CHAIN_NEAR);
        // 8 instructions a tick (8,192 per 1,024): 10,000 ticks are 80,000
        // instructions, and the run takes half.
        assert_eq!(chain_budget(Some(10_000), 8192), 40_000);
        // Near the deadline the least, far from it the most.
        assert_eq!(chain_budget(Some(10), 8192), CHAIN_NEAR);
        assert_eq!(chain_budget(Some(0), 8192), CHAIN_NEAR);
        assert_eq!(chain_budget(Some(10_000_000), 8192), CHAIN_SLICE);
        assert_eq!(chain_budget(Some(u64::MAX), u64::MAX >> 2), CHAIN_SLICE);
        // The speed: the first measure, then a quarter of the way to each.
        assert_eq!(learn_rate(0, 8000, 1000), 8192);
        assert_eq!(learn_rate(8192, 0, 1000), 6144);
        assert_eq!(learn_rate(8192, 8000, 0), 8192);
        assert_eq!(learn_rate(0, u64::MAX, 1), u64::MAX >> 2);
        // A run that follows the budget meets the deadline: each run takes
        // half of what is left, until the least.
        let mut left = 1_000_000u64;
        let mut runs = 0;
        while left > 0 {
            let ticks = left.div_ceil(8);
            let run = chain_budget(Some(ticks), 8192).min(left);
            left -= run;
            runs += 1;
        }
        assert!(runs < 40, "{runs}");
    }

    /// Card #1217: with the JIT and chaining on, a machine CPU whose budget
    /// is many times what runs up to the deadline of its timer leaves its
    /// loop near the deadline, and its speed is measured on the way. The
    /// counter is the instructions that ran, four a tick: a counter of host
    /// time went on while a loaded host did not run the thread.
    #[test]
    fn a_machine_cpu_in_chained_code_leaves_its_loop_when_its_timer_is_due() {
        let budget = 300_000_000;
        let mut cpu = cpu(&LOOP);
        cpu.set_jit(true).unwrap();
        cpu.set_chaining(true).unwrap();
        cpu.state.set_x(1, budget);
        cpu.instructions_per_tick = Some(4);
        cpu.lines = Some(std::sync::Arc::new(Lines::default()));
        let timer = &mut cpu.state.system.timers[1];
        timer.compare = 200_000;
        timer.set_control(1);
        assert_eq!(cpu.run(budget), Stop::Budget);
        // Not before the deadline, and past it by the run that crossed it
        // and at most one more, which ends the wait for the next reading.
        let due = 4 * 200_000;
        assert!(
            (due..due + 2 * CHAIN_NEAR).contains(&cpu.instructions),
            "{}",
            cpu.instructions
        );
        // Four instructions a tick are 4,096 per 1,024 ticks.
        assert!((4000..=4200).contains(&cpu.rate), "{}", cpu.rate);
        assert!(cpu.jit_counts().compiled_runs > 0);
    }

    /// Card #1217: an interrupt line that another thread raises while a
    /// machine CPU runs chained code whose budget does not end is taken in
    /// that run: the kick ends the compiled code at its next block head,
    /// and the loop reads the line.
    #[test]
    fn a_line_raised_by_another_thread_ends_a_chained_run_without_an_end() {
        use std::sync::Arc;
        let mut cpu = with_vectors(&LOOP);
        cpu.memory
            .write(VECTORS + 0x280, &HVC_0.to_le_bytes())
            .unwrap();
        cpu.set_jit(true).unwrap();
        cpu.set_chaining(true).unwrap();
        cpu.state.set_x(1, u64::MAX);
        // IRQ unmasked at EL1.
        cpu.state.daif = 0b1101;
        let lines = Arc::new(Lines::default());
        cpu.lines = Some(lines.clone());
        let raiser = std::thread::spawn({
            let lines = lines.clone();
            move || {
                std::thread::sleep(std::time::Duration::from_millis(20));
                lines.irq.store(true, Ordering::SeqCst);
                lines.kick();
            }
        });
        let budget = 1u64 << 40;
        let stop = cpu.run(budget);
        raiser.join().unwrap();
        assert!(matches!(stop, Stop::Hypercall { .. }), "{stop:?}");
        assert_eq!(
            cpu.taken.map(|taken| taken.cause),
            Some(Cause::Interrupt(exception::Interrupt::Irq))
        );
        assert!(cpu.instructions < budget);
        assert!(cpu.jit_counts().compiled_runs > 0);
    }

    /// Card #1217: `run` gives the mailbox its seat once, not at every run,
    /// and again when the machine gives the CPU other mailboxes: a post on
    /// the new ones kicks the seat of the CPU.
    #[test]
    fn the_mailbox_gets_the_seat_again_when_the_mailboxes_change() {
        use crate::shootdown::{Invalidation, Shootdown};
        use std::sync::Arc;
        let mut cpu = cpu(&LOOP);
        cpu.state.set_x(1, 1_000_000);
        let lines = Arc::new(Lines::default());
        cpu.lines = Some(lines.clone());
        let first = Arc::new(Shootdown::new(2));
        cpu.shootdown = Some((first.clone(), 1));
        assert_eq!(cpu.run(100), Stop::Budget);
        assert!(
            cpu.seated
                .as_ref()
                .is_some_and(|seat| Arc::ptr_eq(seat, &lines.seat))
        );
        assert_eq!(cpu.run(100), Stop::Budget);
        let second = Arc::new(Shootdown::new(2));
        cpu.shootdown = Some((second.clone(), 1));
        assert_eq!(cpu.run(100), Stop::Budget);
        // The seat is in the mailbox of the new machine: a post kicks it.
        // SAFETY: the seat lives in `lines`, and no code runs on it.
        unsafe {
            (*lines.seat.context()).budget = 100;
        }
        second.post(0, Invalidation::All);
        // SAFETY: the seat lives in `lines`, and no code runs on it.
        assert!(unsafe { jit::seat::kicked(lines.seat.context()) });
        // Alone again, the CPU drops the seat that it gave.
        cpu.shootdown = None;
        assert_eq!(cpu.run(100), Stop::Budget);
        assert!(cpu.seated.is_none());
    }
}
