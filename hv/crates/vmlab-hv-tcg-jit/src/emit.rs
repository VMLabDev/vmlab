//! The emitter: one pass over the operations of a block, values in host
//! registers (DESIGN.md H3), guards and exits with their stubs (H9), and
//! the effects that it has no inline form for through the thunk.
//!
//! The frame of the block is the home of every word. A word lives in a
//! host register from its definition, or from its first use when it is
//! used again. A register goes back to the pool at the last use of its
//! word. When the pool is empty, the word whose next use is furthest goes
//! back to its home in the frame: its word is its spill slot. A guest
//! register is read from the state at its first use, and written to the
//! state at the exit of the block.
//!
//! Inline forms (card J6 brought the last ones that a boot needs): every
//! operation of one word, `RBIT` among them on every x86-64 host; the
//! generic operations of two words that a block makes most (`And`, `Or`,
//! `Xor`, `Add` and `Sub` of a bitvector, `Equal`, `NotEqual`, `Slice`,
//! `Concat`, `BitNot`, `Truncate`, `Select`), each value as two words in two
//! registers; and the loads and stores of 1 to 16 bytes over the fast TLB.
//!
//! An atomic read-modify-write is one locked instruction of the host where its
//! page hits (`Atomic`, card #3217).
//!
//! The thunk runs the rest: the exclusive accesses, the other accesses of
//! `Access`, the other generic operations, a guard that fails, and a load or a store
//! that misses the fast TLB (H7) or that its block may not inline. A helper
//! call whose `Effect` names a function of its own is a System V call of
//! that function (H12), with the same arguments as the thunk's, so that it
//! needs no dispatch on the operation; the others go through the thunk.
//!
//! A load or a store of 1 to 8 bytes looks up the fast TLB inline (H7, the
//! layout in `tlb`): the index from the page bits of the address, the tag
//! compared with the page of the last byte of the access (`va + size - 1`,
//! N10), the addend, and the access of the host. So an access that is not
//! aligned to its size hits where it stays in its page, and one that
//! crosses into the next page misses. A pair of 16 bytes hits where its 16
//! bytes are in one page: two accesses of 8 bytes. A store then reads the
//! watch word of its page and asks the thunk to tell the memory when a bit
//! of `WATCH_BITS` is set (card S3, phase asahi GZ10b). A miss is a stub after the block (H7c) that puts the words
//! of the access and of its leave into the frame and runs the access in the
//! thunk, which can leave the block through the exit of its instruction. Before it runs,
//! the words that it reads are in the frame. After it, the words that it
//! wrote are read from the frame. The words that a leave of the block names
//! are in the frame before every effect that can leave through it, so the
//! frame is what the interpreter would have at that point. In a frame that
//! many blocks share (`Shape::shared`) the constants of the leave are not.
//!
//! Flags (DESIGN.md H8): a comparison that the next operation reads, as the
//! condition of a `Select` or of a `Guard`, and nothing else reads, is a
//! `cmp` whose host flags that operation reads: a `cmov` or a `jcc`, with
//! no `setcc` and no `test` between them (H8a). A signed order, which the
//! block form spells as an unsigned order of two values whose sign bits are
//! flipped, is a `cmp` of the values at their width, with a signed
//! condition. A helper call that computes a condition from a lazy flag
//! record of the guest (`LazyCondition`) is inline for the kinds of record
//! that its caller names, and a call for the rest (H8c).
//!
//! Registers: R13 holds the context of the entry, R14 the frame, R15 the
//! register slots of the state. RAX, RCX and RDX are scratch. The others,
//! but RSP, are the pool.
//!
//! Card #1213: an operation of one word computes its result in the
//! register that its word gets, the register of its first operand where
//! nothing reads that operand later, so a result makes no move out of RAX.
//! A load of one word loads into the register of its result. An `Add` of
//! 64 bits that only the address of one inline load or store reads is
//! taken into that access, as a `lea` of a base and a displacement or of a
//! base and an index (`folds`). The outputs of a side exit go to the state
//! straight from their registers, and an output of one word to a slot that
//! its owner keeps narrow (`Shape::narrow`) makes no store to its high half.
//!
//! Sources read: the Intel 64 and IA-32 Architectures Software Developer's
//! Manual, volume 2, for what each instruction computes, and the System V
//! AMD64 ABI for the call of the thunk. The operations are those of
//! `vmlab_hv_tcg_ir::block`.

use crate::asm::Label;
use crate::asm::{
    Alu, Asm, Cond, R8, R9, R10, R11, R12, R13, R14, R15, RAX, RBP, RBX, RCX, RDI, RDX, RSI, RSP,
    Reg, Rm, Shift,
};
use crate::tlb::{ADDEND, ENTRIES, ENTRY_BITS, TAG, WATCH};
use crate::{
    BUDGET, CHAIN, CONTEXT_ACCESSES, CONTEXT_BLOCK, CONTEXT_BUDGET, CONTEXT_CHAINED, CONTEXT_ENV,
    CONTEXT_HITS, CONTEXT_JUMP, CONTEXT_JUMP_GENERATION, CONTEXT_JUMP_SALT, CONTEXT_READS,
    CONTEXT_REFUND, CONTEXT_THUNK, CONTEXT_USER_READS, CONTEXT_USER_WRITES, CONTEXT_WAITERS,
    CONTEXT_WRITES, Features, HOT_PARTS, JUMP, JUMP_ENTRY, JUMP_SETS, JUMP_SHIFT, LOGGED, LOOKUP,
    LOWEST_CODE, MISS, SITES, TERMINAL, VERIFY, WAITED, WATCH_BITS, WATCHED,
};
use vmlab_hv_tcg_ir::block::{Code, FIRST_EFFECT, Generic, Kind as GenericKind, Op, Place, Slot};
use vmlab_hv_tcg_ir::native::{Binary, ScalarType, Unary};

/// What an effect that the caller describes reads and writes: an access of
/// `Code::Access` or a call of `Code::Call`, by the index in its `imm`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Effect {
    pub reads: Vec<Slot>,
    pub writes: Vec<Slot>,
    /// The leave of the block that the effect can leave through.
    pub leave: Option<u32>,
    /// A function that runs the effect in place of the thunk (DESIGN.md
    /// H12), and its second argument: compiled code calls it with the
    /// System V convention as it calls the thunk, `(env, argument, block)`,
    /// with the words that it reads in the frame, and reads what it writes
    /// from there. 0: go on. Anything else: the block leaves with that value.
    /// The address is that of an `extern "sysv64"` function of the type
    /// `crate::Thunk`.
    pub direct: Option<(u64, u64)>,
    /// A helper call that is a condition of a lazy flag record, with the
    /// inline forms of its kinds (H8c).
    pub condition: Option<LazyCondition>,
    /// A pure helper that compiled code calls with its arguments in
    /// registers, in place of `direct` and of the thunk (3e DESIGN.md J13).
    pub registers: Option<Registers>,
    /// A full fence of the host in place of the call: an `mfence` inline,
    /// no thunk and no function (riscv64 3c H1b). It reads and writes no
    /// word and never leaves the block.
    pub fence: bool,
    /// An access of the state of the CPU in place of the call (card #3123).
    pub state: Option<StateAccess>,
    /// An access of `Code::Access` that is an atomic read-modify-write, which
    /// the code makes inline where its page hits (card #3217).
    pub atomic: Option<Atomic>,
}

/// An atomic read-modify-write that compiled code makes itself where the
/// fast TLB holds its page for a write (card #3217): one locked instruction of
/// the host, then the look at the watch word of the page that a store has, then
/// one at `Context::waiters`. A miss runs the access in the thunk (`MISS`).
///
/// A locked instruction of x86-64 is a full barrier: no load or store of the
/// CPU before it in the program is seen after it, and none after it before
/// it, also when a compare finds another value. So it is as strong as every
/// form of a guest's atomic: with acquire, with release, with both and with
/// neither.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Atomic {
    pub op: AtomicOp,
    /// 1, 2, 4 or 8. The owner has checked that the address is a multiple.
    pub bytes: u8,
    /// Made with the rights of the lower level (`USER_ACCESS`).
    pub user: bool,
    /// The words of the address, of the operand, of the value that `Compare`
    /// expects (another operation does not read it) and of the result: what the
    /// memory held, zero-extended. The operands can have any bits above
    /// `bytes`.
    pub address: Slot,
    pub operand: Slot,
    pub expected: Slot,
    pub result: Slot,
}

/// What an `Atomic` makes of the value in the memory and its operand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AtomicOp {
    Add,
    /// The operand, whatever the memory held.
    Swap,
    /// The operand where the memory holds the expected value, else no write.
    Compare,
    /// `old & !operand`, `old ^ operand` and `old | operand`. The host has one
    /// instruction for each that does not give the old value: they are inline
    /// where nothing reads the result, and in the thunk elsewhere.
    Clear,
    Xor,
    Set,
}

impl AtomicOp {
    /// Whether the instruction of the host gives what the memory held.
    fn gives_old(self) -> bool {
        matches!(self, Self::Add | Self::Swap | Self::Compare)
    }
}

/// An access of the state of the CPU that compiled code makes in place of a
/// call, `offset` bytes from the register slots: no thunk and no function.
/// It never leaves the block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StateAccess {
    /// Load `bytes` (1, 2, 4 or 8), zero-extended and shifted left by
    /// `shift`, into the one word that the effect writes.
    Load { offset: i32, bytes: u8, shift: u8 },
    /// Set `bits` of the byte. The word that the effect writes, which
    /// nothing reads, gets no value.
    SetBits { offset: i32, bits: u8 },
    /// Store the byte `value`, as `SetBits` changes one.
    SetByte { offset: i32, value: u8 },
    /// Store the word `value`, which the effect reads, as 8 bytes. The word
    /// that the effect writes, which nothing reads, gets no value.
    Store { offset: i32, value: Slot },
}

/// A pure helper call whose words go to the function in the argument
/// registers of the System V convention and come back in RAX and RDX
/// (3e DESIGN.md J13): no thunk, and no Rust code that finds the call and
/// reads its arguments from the frame. It never leaves the block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Registers {
    /// The address of an `extern "sysv64"` function of the type
    /// `crate::RegisterFn`, or `crate::StackedFn` for seven arguments.
    pub function: u64,
    /// The words of its arguments, in the order RDI, RSI, RDX, RCX, R8, R9
    /// and the stack: at most seven, each one that the effect reads. The
    /// registers past them hold no value that the function may read.
    pub args: Vec<Slot>,
    /// The words that RAX and then RDX fill: at most two, and the words that
    /// the effect writes, in that order.
    pub results: Vec<Slot>,
}

impl Registers {
    /// Whether the call fits the effect that holds it.
    fn fits(&self, reads: &[Slot], writes: &[Slot]) -> bool {
        self.args.len() <= ARGUMENT_REGISTERS.len() + 1
            && self.results.len() <= 2
            && self.args.iter().all(|word| reads.contains(word))
            && self.results == writes
    }
}

/// The bytes that `Code::Zero` clears: an aligned block, which is in one
/// page.
pub const ZERO_BYTES: u8 = 64;

/// The argument registers of the System V convention, in order.
const ARGUMENT_REGISTERS: [Reg; 6] = [RDI, RSI, RDX, RCX, R8, R9];

/// A helper call whose result is whether a condition holds for a lazy flag
/// record of the guest: a kind and two operands (DESIGN.md H8c). The caller
/// knows the guest. It names each kind of record that has an inline form,
/// and the form. The call runs for a record of any other kind. The forms
/// are used only where the word `code` is the constant `code_value`: they
/// are the forms of that one condition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LazyCondition {
    pub kind: Slot,
    pub a: Slot,
    pub b: Slot,
    pub code: Slot,
    pub code_value: u64,
    /// The word of the result: 0 or 1.
    pub result: Slot,
    /// Each kind of record with its form, tried in order. The owner can
    /// lend a table of its own, so that a block makes no heap call for it.
    pub cases: std::borrow::Cow<'static, [(u64, FlagTest)]>,
}

/// The host operation whose flags a `FlagTest::Host` reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlagOperation {
    /// `cmp a, b`: the flags of `a - b`.
    Sub,
    /// `add a, b`: the flags of `a + b`.
    Add,
    /// `test a, a`: the flags of `a`, with CF and OF clear.
    Test,
}

/// How a condition follows from the operands of one kind of record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlagTest {
    /// It holds, or does not, whatever the operands are.
    Always(bool),
    /// The host condition `cond` after `operation` on the low 32 bits of
    /// the operands, or on all 64 when `wide`.
    Host {
        operation: FlagOperation,
        wide: bool,
        cond: Cond,
    },
    /// The bit `a & 15` of the mask: a record that holds the flags
    /// themselves in the low four bits of `a`.
    Table(u16),
}

/// The flags CF, ZF, SF and OF of `cmp a, b` in 64 bits, or in 32 when not
/// `wide`, from the definition of `sub` in volume 2 of the Intel manual.
pub fn sub_flags(a: u64, b: u64, wide: bool) -> (bool, bool, bool, bool) {
    let (width, mask) = if wide {
        (64, u64::MAX)
    } else {
        (32, u64::from(u32::MAX))
    };
    let (a, b) = (a & mask, b & mask);
    let result = a.wrapping_sub(b) & mask;
    let sign = |value: u64| value >> (width - 1) & 1 == 1;
    (
        a < b,
        result == 0,
        sign(result),
        sign(a) != sign(b) && sign(result) != sign(a),
    )
}

/// The flags of `add a, b`, as `sub_flags` gives those of `cmp`.
pub fn add_flags(a: u64, b: u64, wide: bool) -> (bool, bool, bool, bool) {
    let (width, mask) = if wide {
        (64, u64::MAX)
    } else {
        (32, u64::from(u32::MAX))
    };
    let (a, b) = (a & mask, b & mask);
    let sum = u128::from(a) + u128::from(b);
    let result = sum as u64 & mask;
    let sign = |value: u64| value >> (width - 1) & 1 == 1;
    (
        sum >> width != 0,
        result == 0,
        sign(result),
        sign(a) == sign(b) && sign(result) != sign(a),
    )
}

impl FlagTest {
    /// Whether the test holds for the operands, by the definitions of the
    /// host instructions: what the compiled form must give.
    pub fn evaluate(self, a: u64, b: u64) -> bool {
        match self {
            FlagTest::Always(holds) => holds,
            FlagTest::Table(mask) => mask >> (a & 15) & 1 == 1,
            FlagTest::Host {
                operation,
                wide,
                cond,
            } => {
                let (cf, zf, sf, of) = match operation {
                    FlagOperation::Sub => sub_flags(a, b, wide),
                    FlagOperation::Add => add_flags(a, b, wide),
                    FlagOperation::Test => {
                        let (_, zf, sf, _) = sub_flags(a, 0, wide);
                        (false, zf, sf, false)
                    }
                };
                cond.holds(cf, zf, sf, of)
            }
        }
    }
}

/// How the loads and stores of 1 to 8 bytes of a block reach memory.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Memory {
    /// Every one through the thunk.
    #[default]
    Thunk,
    /// Inline over the fast TLB, but those whose `aux` has `THUNK_ACCESS`.
    Inline,
    /// As `Inline`, and every hit asks the thunk to keep the access
    /// (`LOGGED`): for an owner that keeps the accesses of its CPU, such as
    /// a lockstep against another emulator. The lookup is the same code.
    Logged,
}

/// The bit of `Op::aux` of a load or a store that goes through the thunk
/// whatever the block's `Memory` says. The owner sets it where its fast
/// TLB does not answer for the access.
pub const THUNK_ACCESS: u8 = 0x80;
/// The bit of `Op::aux` of a load or a store of 1 to 8 bytes, or a pair,
/// that is made with the rights of the lower level whatever the level of
/// the block (`LDTR` and `STTR` of aarch64, card #1221): its inline lookup
/// reads the tables `Context::user_reads` and `Context::user_writes` in
/// place of `reads` and `writes`. The owner sees the bit in its thunk too.
pub const USER_ACCESS: u8 = 0x40;
/// The bits of `Op::aux` of a load or a store that the emitter does not
/// read: the owner's, for its thunk (the alignment of Device memory on
/// aarch64). An inline hit asks only that the bytes of the access are in
/// the page of the entry (N10), so an owner whose memory asks more of an
/// address in some page fills no entry for that page.
pub const OWNER: u8 = 0x3f;

/// How a block that can be chained to starts and ends (DESIGN.md H5, H6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chain {
    /// The address of the frame of the block: its head loads it, because
    /// a block reached by a jump finds the frame of another one in R14. Not
    /// read with `Shape::shared`: every block works in the frame that the
    /// run was entered with (`Jit::enter`).
    pub frame: u64,
    /// What names the block: its code stores it in `Context::block` where
    /// it leaves, and gives it to the thunk and to the functions that it
    /// calls (card #3133).
    pub tag: u64,
    /// The key in the jump cache of the context that the end of the block
    /// leaves in: that of the block, where no instruction of it changes the
    /// context. Not 0, and of at most 32 bits.
    pub key: u64,
    /// The key of the context of the block, in which a side exit leaves.
    pub side_key: u64,
    /// The offset of its first instruction in its 4 KiB page.
    pub page_offset: u32,
    /// Whether its exits look for the code of the next block: `sites`,
    /// linked jumps to a target in the same page, and `jumps`, the jump
    /// cache for the rest. Without either, the block leaves with `DONE`, and
    /// without one, its exits leave with `DONE` where it would serve them.
    pub sites: bool,
    pub jumps: bool,
    /// A hit of the jump cache leaves with `VERIFY` instead of jumping, so
    /// that the owner can compare the entry with its own lookup (a check
    /// for a bisect).
    pub verify: bool,
    /// A miss of the jump cache calls the thunk with `JUMP` before it
    /// leaves (card J10): the owner can give the code of the target, and
    /// the run goes on. Not with `verify`.
    pub serve: bool,
    /// The block ends before an instruction that its owner runs
    /// (`NextPc::Fixed`): its end calls the thunk with `TERMINAL`, which
    /// can run that instruction and give the code of the next block (card
    /// T3-D2). Without it, such a block leaves with `DONE`.
    pub terminal: bool,
}

/// What the block makes of the PC of the state at its end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NextPc {
    /// The PC moves by a constant: the block ends before an instruction
    /// that its owner runs. It leaves with `DONE`.
    Fixed(u64),
    /// The PC moves by the value of a word.
    Relative(Place),
    /// The PC is the value of a word.
    Absolute(Place),
}

/// The PC at the end of a block: the register slot that holds it, and how
/// it changes. No operation of a block writes that slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Next {
    pub pc: u32,
    pub kind: NextPc,
}

/// A side exit of a superblock (DESIGN.md J14): the guard of the leave
/// `leave` ends the block there as its end does. The stub of the guard
/// writes `outputs` to the state, moves the PC of the state by `distance`
/// (a target in the page of the block), counts the `skipped` instructions
/// that the head took for the rest of the block in `Context::refund`, and
/// leaves through a jump that its owner links, as an exit of the end does.
/// In a block without `Chain::sites` it goes through the jump cache instead.
/// The leave has no operations of its own: the block computes every word
/// that the outputs read before the guard.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Side {
    pub leave: u32,
    pub outputs: Vec<(u32, Place)>,
    pub distance: u64,
    pub skipped: u32,
}

/// A block as the emitter sees it.
pub struct Shape<'a> {
    pub ops: &'a [Op],
    pub generics: &'a [Generic],
    /// The frame with the constants in place.
    pub frame: &'a [u64],
    /// What each access of `Code::Access` touches, by its index.
    pub accesses: &'a [Effect],
    /// What each helper call of `Code::Call` touches, by its index.
    pub calls: &'a [Effect],
    /// The words that each leave of the block reads.
    pub leaves: &'a [Vec<Slot>],
    /// Words of the frame, register slot: read from the state.
    pub inputs: &'a [(Place, u32)],
    /// Register slot, words of the frame: written to the state at the end.
    pub outputs: &'a [(u32, Place)],
    pub instructions: u32,
    /// The head and the exits of a block that is chained (H5). `None`: the
    /// frame is the one that `enter` names, and the block leaves with
    /// `DONE`.
    pub chain: Option<Chain>,
    /// The PC at the end of the block. `None`: the block does not change
    /// it.
    pub next: Option<Next>,
    /// How its loads and stores of 1 to 8 bytes reach memory (H7).
    pub memory: Memory,
    /// The side exits of a superblock (J14). A guard of a leave that is not
    /// here, or of one that cannot be linked, calls the thunk.
    pub sides: &'a [Side],
    /// The register slots of one word, bit `r` for the slot `r`: the high
    /// half of each is 0 whenever a block is entered, and the owner never
    /// puts anything else there. An output of one word to such a slot
    /// writes its low half only (card #1213): the store of zero to the
    /// high half would be dead. Slots past 127 are never narrow.
    pub narrow: u128,
    /// `None`: the block has a frame of its own, `frame`, with its
    /// constants in place, and the thunk names an operation by its index in
    /// `ops`. `Some`: many blocks work in one frame, which holds no
    /// constant of any of them (card #3125). The code puts each constant
    /// that an operation of the thunk or of a function reads into its word
    /// before the call, but no constant that only a leave reads: the owner
    /// knows those. The list has the number by which the thunk names each
    /// operation of `ops`.
    pub shared: Option<&'a [u32]>,
}

/// Whether the emitter has an inline form for `generic`, which then never
/// comes to the thunk.
pub fn inlines(generic: &Generic) -> bool {
    let ty = generic.ty();
    let dst = generic.dst();
    let form = match generic.kind() {
        GenericKind::Binary(
            Binary::And | Binary::Or | Binary::Xor | Binary::Equal | Binary::NotEqual,
        )
        | GenericKind::Slice { .. }
        | GenericKind::Concat { .. }
        | GenericKind::Unary(Unary::BitNot | Unary::Truncate(_)) => true,
        GenericKind::Binary(Binary::Add | Binary::Sub | Binary::Mul) => {
            matches!(ty, ScalarType::Bits(_))
        }
        GenericKind::Select => !generic.args()[0].wide,
        _ => false,
    };
    form && dst.slot != 0 && !(dst.wide && dst.slot == Slot::MAX)
}

/// A defect that the emitter puts into its code on purpose, for the tests
/// that show that K2 and K3 catch a wrong form (3e DESIGN.md J2). Only a
/// test turns one on: `Jit::seed_defect`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Defect {
    #[default]
    None,
    /// `Code::Add` subtracts.
    AddSubtracts,
    /// A call does not keep this register, one of `CALLER_SAVED` by its
    /// place there (card #3170).
    CallForgets(u8),
}

/// Why the emitter made no code for a block. The block runs in the
/// interpreter (H2b).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// An operation that the emitter has no form for on this host.
    Form(Code),
    /// A block that does not fit the region, or a frame or a register slot
    /// past the reach of a displacement.
    Size,
    /// A word or an index that the block does not hold.
    Malformed,
}

const POOL: [Reg; 9] = [RBX, RBP, R12, RSI, RDI, R8, R9, R10, R11];
/// The registers of the pool that a call does not keep.
const CALLER_SAVED: [Reg; 6] = [RSI, RDI, R8, R9, R10, R11];

/// The registers of the pool that a call keeps by pushing them.
struct Saved {
    regs: [Reg; CALLER_SAVED.len()],
    len: usize,
}

impl Saved {
    fn as_slice(&self) -> &[Reg] {
        &self.regs[..self.len]
    }
}

/// Where the value of a word is when it is in no register.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Home {
    /// Its word of the frame.
    Frame,
    /// A register slot of the state, at this offset in bytes: an input
    /// that is not read yet.
    Slot(i32),
    /// A constant of the frame. Its word holds it, and nothing writes it.
    Const(u64),
}

#[derive(Clone, Copy, Debug)]
struct Word {
    home: Home,
    reg: Option<Reg>,
    /// The register holds a value that the frame does not.
    dirty: bool,
}

/// An operand as an instruction reads it.
#[derive(Clone, Copy, Debug)]
enum Val {
    Reg(Reg),
    Mem(Rm),
    Imm(u64),
}

/// The address of an inline load or store: the value of its word, or the
/// two operands of the addition that it folds (`folds`).
#[derive(Clone, Copy, Debug)]
enum Address {
    Word(Val),
    Sum(Val, Val),
}

/// The words that `op` reads, then those that it writes, pushed onto `out`:
/// the index in `out` at which the writes start.
fn uses_of(op: &Op, generics: &[Generic], shape: &Shape, out: &mut Vec<Slot>) -> Option<usize> {
    fn place(out: &mut Vec<Slot>, place: Place) {
        out.push(place.slot);
        if place.wide {
            out.push(place.slot + 1);
        }
    }
    let leave = |out: &mut Vec<Slot>, index: u64| -> Option<()> {
        out.extend_from_slice(shape.leaves.get(index as usize)?);
        Some(())
    };
    let writes;
    match op.code {
        Code::Add
        | Code::Sub
        | Code::Mul
        | Code::And
        | Code::Or
        | Code::Xor
        | Code::ShiftLeft
        | Code::ShiftRight
        | Code::ArithmeticShiftRight
        | Code::Equal
        | Code::NotEqual
        | Code::Less
        | Code::LessEqual
        | Code::Concat => {
            out.extend_from_slice(&[op.a, op.b]);
            writes = out.len();
            out.push(op.dst);
        }
        Code::IsZero
        | Code::BitNot
        | Code::Negate
        | Code::SignExtend
        | Code::LeadingZeros
        | Code::TrailingZeros
        | Code::ReverseBits
        | Code::ReverseBytes
        | Code::PopCount
        | Code::Slice => {
            out.push(op.a);
            writes = out.len();
            out.push(op.dst);
        }
        Code::Select => {
            out.extend_from_slice(&[op.a, op.b, Slot::try_from(op.imm).ok()?]);
            writes = out.len();
            out.push(op.dst);
        }
        Code::Widen => {
            let high = op.dst.checked_add(1)?;
            out.push(op.a);
            writes = out.len();
            out.extend_from_slice(&[op.dst, high]);
        }
        Code::Generic => {
            let generic = generics.get(op.imm as usize)?;
            for arg in generic.args() {
                place(out, arg);
            }
            writes = out.len();
            place(out, generic.dst());
        }
        Code::Guard => {
            out.push(op.a);
            leave(out, op.imm)?;
            writes = out.len();
        }
        Code::Load1 | Code::Load2 | Code::Load4 | Code::Load8 => {
            out.push(op.a);
            leave(out, op.imm)?;
            writes = out.len();
            out.push(op.dst);
        }
        Code::Store1 | Code::Store2 | Code::Store4 | Code::Store8 => {
            out.extend_from_slice(&[op.a, op.b]);
            leave(out, op.imm)?;
            writes = out.len();
        }
        Code::Zero => {
            out.push(op.a);
            leave(out, op.imm)?;
            writes = out.len();
        }
        // Two words from `dst` on, and from `b` (low) and `dst` (high).
        Code::LoadPair => {
            let high = op.dst.checked_add(1)?;
            out.push(op.a);
            leave(out, op.imm)?;
            writes = out.len();
            out.extend_from_slice(&[op.dst, high]);
        }
        Code::StorePair => {
            out.extend_from_slice(&[op.a, op.b, op.dst]);
            leave(out, op.imm)?;
            writes = out.len();
        }
        Code::Access | Code::Call => {
            let effect = if op.code == Code::Access {
                shape.accesses.get(op.imm as usize)?
            } else {
                shape.calls.get(op.imm as usize)?
            };
            out.extend_from_slice(&effect.reads);
            if let Some(index) = effect.leave {
                leave(out, index.into())?;
            }
            writes = out.len();
            out.extend_from_slice(&effect.writes);
        }
    }
    Some(writes)
}

/// An operand of a comparison that becomes host flags: a word, or a
/// constant that no word holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operand {
    Word(Slot),
    Imm(u64),
}

/// A comparison that the operation after it reads as host flags (H8a):
/// `cmp left, right` in 64 bits, or in 32 when not `wide`, then `cond`.
/// With `test`, a comparison of `left AND right` with zero: `test left,
/// right`.
#[derive(Clone, Copy, Debug)]
struct Fusion {
    left: Operand,
    right: Operand,
    cond: Cond,
    wide: bool,
    test: bool,
}

impl Fusion {
    fn words(&self) -> impl Iterator<Item = Slot> {
        [self.left, self.right]
            .into_iter()
            .filter_map(|operand| match operand {
                Operand::Word(word) => Some(word),
                Operand::Imm(_) => None,
            })
    }
}

/// The comparisons of the block that become host flags (H8a): for each
/// operation, the comparison that it reads as flags, and whether the
/// emitter skips it because the operation after it reads it so. The uses of
/// the operands move to the operation that reads the flags.
fn fusions(
    ops: &[Op],
    leaves: &[Vec<Slot>],
    homes: &[Home],
    uses: &mut [Vec<u32>],
    fused: &mut [Option<Fusion>],
    skip: &mut [bool],
) {
    for i in 0..ops.len().saturating_sub(1) {
        let op = ops[i];
        let cond = match op.code {
            Code::Equal | Code::IsZero => Cond::E,
            Code::NotEqual => Cond::Ne,
            Code::Less => Cond::B,
            Code::LessEqual => Cond::Be,
            _ => continue,
        };
        let j = i + 1;
        let consumer = ops[j];
        let reads_flags = match consumer.code {
            Code::Select => {
                consumer.imm == u64::from(op.dst) && consumer.a != op.dst && consumer.b != op.dst
            }
            Code::Guard => {
                consumer.a == op.dst
                    && leaves
                        .get(consumer.imm as usize)
                        .is_some_and(|leave| !leave.contains(&op.dst))
            }
            _ => false,
        };
        let right = if op.code == Code::IsZero {
            Operand::Imm(0)
        } else {
            Operand::Word(op.b)
        };
        if !reads_flags
            || uses[usize::from(op.dst)] != [j as u32]
            || op.a == op.dst
            || right == Operand::Word(op.dst)
        {
            continue;
        }
        let mut fusion = Fusion {
            left: Operand::Word(op.a),
            right,
            cond,
            wide: true,
            test: false,
        };
        // The comparison and the operations before it that it takes in:
        // at most two more.
        let mut group = [i; 3];
        let mut grouped = 1;
        let with_zero = match op.code {
            Code::IsZero => true,
            Code::Equal | Code::NotEqual => homes[usize::from(op.b)] == Home::Const(0),
            _ => false,
        };
        if with_zero && let Some((x, y, wide, at)) = conjunction(ops, i, uses) {
            fusion = Fusion {
                left: Operand::Word(x),
                right: Operand::Word(y),
                cond,
                wide,
                test: true,
            };
            group[1] = at;
            grouped = 2;
        } else if matches!(op.code, Code::Less | Code::LessEqual)
            && let Some((x, y, wide, flips)) = signed(ops, i, homes, uses)
        {
            fusion = Fusion {
                left: x,
                right: y,
                cond: if op.code == Code::Less {
                    Cond::L
                } else {
                    Cond::Le
                },
                wide,
                test: false,
            };
            for at in flips.into_iter().flatten() {
                group[grouped] = at;
                grouped += 1;
            }
        }
        let group = &group[..grouped];
        for word in fusion.words() {
            let list = &mut uses[usize::from(word)];
            list.retain(|at| !group.contains(&(*at as usize)));
            let at = list.partition_point(|at| *at < j as u32);
            if list.get(at) != Some(&(j as u32)) {
                list.insert(at, j as u32);
            }
        }
        for &at in group {
            skip[at] = true;
            uses[usize::from(ops[at].dst)].clear();
        }
        fused[j] = Some(fusion);
    }
}

/// A comparison with zero at `i` of the result of an `And` just before it
/// that nothing else reads, of 64 bits or of 32: the operands of the `And`,
/// whether it is of 64 bits, and its place.
fn conjunction(ops: &[Op], i: usize, uses: &[Vec<u32>]) -> Option<(Slot, Slot, bool, usize)> {
    let at = i.checked_sub(1)?;
    let def = ops[at];
    if def.code != Code::And || def.dst != ops[i].a || uses[usize::from(def.dst)] != [i as u32] {
        return None;
    }
    let wide = match def.imm {
        u64::MAX => true,
        0xffff_ffff => false,
        _ => return None,
    };
    if [def.a, def.b].contains(&ops[i].dst) {
        return None;
    }
    Some((def.a, def.b, wide, at))
}

/// A signed order at `i`: an unsigned order of two values whose sign bits
/// are flipped, each by an operation just before it that nothing else
/// reads, or as a constant. The values, whether their width is 64 bits
/// (else 32), and the operations that flip them.
fn signed(
    ops: &[Op],
    i: usize,
    homes: &[Home],
    uses: &[Vec<u32>],
) -> Option<(Operand, Operand, bool, [Option<usize>; 2])> {
    let op = ops[i];
    let constant = |word: Slot| match homes[usize::from(word)] {
        Home::Const(value) => Some(value),
        _ => None,
    };
    // A flip of the operations before `i`: the value and its width.
    let flip = |word: Slot| -> Option<(Slot, bool, usize)> {
        let at = (i.saturating_sub(2)..i)
            .rev()
            .find(|at| ops[*at].dst == word)?;
        let def = ops[at];
        if def.code != Code::Xor || uses[usize::from(word)] != [i as u32] {
            return None;
        }
        let (value, sign) = match (constant(def.a), constant(def.b)) {
            (_, Some(sign)) => (def.a, sign),
            (Some(sign), None) => (def.b, sign),
            (None, None) => return None,
        };
        let wide = match (sign, def.imm) {
            (0x8000_0000_0000_0000, u64::MAX) => true,
            (0x8000_0000, 0xffff_ffff) => false,
            _ => return None,
        };
        Some((value, wide, at))
    };
    let x = flip(op.a);
    let y = flip(op.b);
    let wide = match (x, y) {
        (Some((_, a, at_a)), Some((_, b, at_b))) if a == b && at_a != at_b => a,
        (Some((_, wide, _)), None) | (None, Some((_, wide, _))) => wide,
        _ => return None,
    };
    let sign = if wide { 1u64 << 63 } else { 1 << 31 };
    // The other operand is a constant with its sign bit flipped already.
    let operand = |word: Slot, flipped: Option<(Slot, bool, usize)>| match flipped {
        Some((value, _, _)) => Some(Operand::Word(value)),
        None => constant(word)
            .filter(|value| wide || *value <= u64::from(u32::MAX))
            .map(|value| Operand::Imm(value ^ sign)),
    };
    let left = operand(op.a, x)?;
    let right = operand(op.b, y)?;
    let flips = [x.map(|(_, _, at)| at), y.map(|(_, _, at)| at)];
    // A value read later than its place must not be written in between.
    let first = flips.into_iter().flatten().min()?;
    for operand in [left, right] {
        if let Operand::Word(word) = operand
            && (first..=i).any(|at| ops[at].dst == word)
        {
            return None;
        }
    }
    Some((left, right, wide, flips))
}

/// The additions of the block that its inline loads and stores take into
/// their address (3e card #1213): an `Add` of 64 bits whose result only
/// the address of one inline access reads, not its leave, and whose
/// operands no operation between them writes. The access computes the
/// address with a `lea`, and the emitter skips the `Add`. `folded[j]` is
/// the pair of operands for the access `j`. The uses of the operands move
/// to the access.
fn folds(
    shape: &Shape,
    slots: &[Slot],
    spans: &[Span],
    uses: &mut [Vec<u32>],
    folded: &mut [Option<(Slot, Slot)>],
    skip: &mut [bool],
) {
    let ops = shape.ops;
    for i in 0..ops.len() {
        let op = ops[i];
        if skip[i] || op.code != Code::Add || op.imm != u64::MAX {
            continue;
        }
        let word = op.dst;
        let [j] = uses[usize::from(word)][..] else {
            continue;
        };
        let j = j as usize;
        let Some(access) = ops.get(j) else {
            continue;
        };
        if skip[j] || folded[j].is_some() || inline_access(access, shape.memory).is_none() {
            continue;
        }
        // The address, and nothing else of the access: not the value of a
        // store, not its leave (whose stub would want it in the frame), and
        // not the result of a load.
        let leave = shape.leaves.get(access.imm as usize);
        // `Code::Zero` reads its address alone, and has the word 0 as `b` and
        // `dst`.
        let is_store = matches!(
            access.code,
            Code::Store1 | Code::Store2 | Code::Store4 | Code::Store8 | Code::StorePair
        );
        let zero = access.code == Code::Zero;
        if access.a != word
            || (is_store && access.b == word)
            || (!is_store && !zero && access.dst == word)
            || (access.code == Code::StorePair && access.dst == word)
            || (access.code == Code::LoadPair && access.dst.wrapping_add(1) == word)
            || leave.is_none_or(|leave| leave.contains(&word))
            || [op.a, op.b].contains(&word)
        {
            continue;
        }
        // The operands hold at the access the values that they held at
        // the addition.
        if spans[i + 1..j]
            .iter()
            .any(|span| span.writes(slots).iter().any(|w| *w == op.a || *w == op.b))
        {
            continue;
        }
        for operand in [op.a, op.b] {
            let list = &mut uses[usize::from(operand)];
            list.retain(|at| *at as usize != i);
            let at = list.partition_point(|at| *at < j as u32);
            if list.get(at) != Some(&(j as u32)) {
                list.insert(at, j as u32);
            }
        }
        uses[usize::from(word)].clear();
        skip[i] = true;
        folded[j] = Some((op.a, op.b));
    }
}

/// The code that all blocks of a JIT share, by its addresses in the region.
#[derive(Clone, Copy, Debug, Default)]
pub struct Common {
    /// The exit of the trampoline.
    pub exit: u64,
    /// The lookups in the jump cache (`lookup`), by `lookup_index`.
    pub lookups: [u64; 4],
}

/// The place in `Common::lookups` of the lookup with `serve` and `counting`.
pub fn lookup_index(serve: bool, counting: bool) -> usize {
    usize::from(serve) + 2 * usize::from(counting)
}

/// Look the PC in RAX up in the jump cache with the key in the low half of
/// RSI (H6): on a hit RDX is its entry, and a miss goes to `miss`. It keeps
/// RAX and the low half of RSI: a generation has no bit there. RCX, RDI and R8
/// hold nothing here. The second entry of the set changes places with the
/// first when it is the one (macos-m1 card #3866).
fn probe(asm: &mut Asm, miss: Label) {
    let (other, hit) = (asm.label(), asm.label());
    // The place `jump_index` of the PC, in bytes: the bits 0 and 1 of a PC
    // are not of it.
    asm.mov(RDX, Rm::Reg(RAX));
    asm.shift_imm(Shift::Shl, RDX, JUMP_SHIFT - 2);
    asm.alu(Alu::Xor, RDX, Rm::Mem(R13, CONTEXT_JUMP_SALT));
    asm.alu_imm32(
        Alu::And,
        Rm::Reg(RDX),
        ((JUMP_SETS - 1) << JUMP_SHIFT) as u32,
    );
    asm.alu(Alu::Add, RDX, Rm::Mem(R13, CONTEXT_JUMP));
    asm.alu(Alu::Add, RSI, Rm::Mem(R13, CONTEXT_JUMP_GENERATION));
    asm.alu(Alu::Cmp, RAX, Rm::Mem(RDX, 0));
    asm.jcc(Cond::Ne, other);
    asm.alu(Alu::Cmp, RSI, Rm::Mem(RDX, 8));
    asm.jcc(Cond::Ne, other);
    asm.bind(hit);
    asm.cold(true);
    asm.bind(other);
    asm.alu(Alu::Cmp, RAX, Rm::Mem(RDX, JUMP_ENTRY));
    asm.jcc(Cond::Ne, miss);
    asm.alu(Alu::Cmp, RSI, Rm::Mem(RDX, JUMP_ENTRY + 8));
    asm.jcc(Cond::Ne, miss);
    // RAX and RSI are two words of the second entry already.
    for (at, word) in [(0, RAX), (8, RSI), (16, RDI), (24, R8)] {
        if at >= 16 {
            asm.mov(word, Rm::Mem(RDX, JUMP_ENTRY + at));
        }
        asm.mov(RCX, Rm::Mem(RDX, at));
        asm.store(Rm::Mem(RDX, at), word);
        asm.store(Rm::Mem(RDX, JUMP_ENTRY + at), RCX);
    }
    asm.jmp(hit);
    asm.cold(false);
}

/// The end of every block whose next PC no linked jump reaches (H6, card
/// #3133): blocks jump here with the PC in RAX, the key of their context in
/// RSI, and every output in the state. A hit goes on to its code. A miss
/// with `serve` asks the thunk first (`JUMP`, card J10), and leaves with
/// `LOOKUP` through `exit`. It does not know the block that came, so
/// `Context::block` does not name it.
pub fn lookup(asm: &mut Asm, exit: Label, serve: bool, counting: bool) {
    let miss = asm.label();
    probe(asm, miss);
    if counting {
        asm.alu_imm(Alu::Add, Rm::Mem(R13, CONTEXT_HITS), 1);
    }
    asm.jmp_indirect(Rm::Mem(RDX, 16));
    asm.bind(miss);
    if serve {
        // No host register but those of the context holds anything.
        let leave = asm.label();
        asm.mov(RDI, Rm::Mem(R13, CONTEXT_ENV));
        // The key without the generation that `probe` may have added.
        asm.mov32(RSI, RSI);
        asm.mov_imm(RAX, JUMP);
        asm.alu(Alu::Or, RSI, Rm::Reg(RAX));
        asm.xor32(RDX, RDX);
        asm.call_indirect(Rm::Mem(R13, CONTEXT_THUNK));
        asm.test(RAX, RAX);
        asm.jcc(Cond::E, leave);
        asm.jmp_reg(RAX);
        asm.bind(leave);
    }
    asm.mov_imm(RAX, LOOKUP);
    asm.jmp(exit);
}

struct Emitter<'a> {
    asm: Asm,
    /// Where each word is at the head of the block.
    initial: Vec<Home>,
    words: Vec<Word>,
    owner: [Option<Slot>; 16],
    /// The positions at which each word is read, in order.
    uses: Vec<Vec<u32>>,
    cursor: Vec<usize>,
    pinned: u16,
    common: Common,
    /// Why the block gets no code, when its end finds it out.
    refused: Option<Refused>,
    /// The code of the block that names it and leaves, for one that chains.
    leave: Option<Label>,
    features: Features,
    defect: Defect,
    align_jumps: bool,
    counting: bool,
    shape: &'a Shape<'a>,
    /// The lazy conditions emitted inline.
    lazy: u64,
    /// The words that an operation reads with those of the comparison that
    /// it takes in (H8a), and the exits that chain: buffers of `Scratch`.
    all: Vec<Slot>,
    sites: Vec<(Label, Label)>,
    /// The bytes of the hot code by `HOT_PARTS`.
    hot: [u32; HOT_PARTS.len()],
}

/// The places of `HOT_PARTS`.
#[derive(Clone, Copy)]
enum Part {
    Head,
    Loads,
    Stores,
    OneWord,
    TwoWords,
    Calls,
    WriteBack,
    NextPc,
    JumpCache,
}

impl Emitter<'_> {
    /// The hot code since the last call of this is of `part`.
    fn part(&mut self, part: Part) {
        let before: u32 = self.hot.iter().sum();
        self.hot[part as usize] += self.asm.hot_len() as u32 - before;
    }

    fn frame(slot: Slot) -> Rm {
        Rm::Mem(R14, i32::from(slot) * 8)
    }

    /// The next position after `after` at which `word` is read.
    fn next_use(&mut self, word: Slot, after: u32) -> Option<u32> {
        let w = usize::from(word);
        let uses = &self.uses[w];
        let cursor = &mut self.cursor[w];
        while *cursor < uses.len() && uses[*cursor] <= after {
            *cursor += 1;
        }
        uses.get(*cursor).copied()
    }

    fn unbind(&mut self, word: Slot) {
        let w = &mut self.words[usize::from(word)];
        if let Some(reg) = w.reg.take() {
            self.owner[usize::from(reg.0)] = None;
            self.pinned &= !(1 << reg.0);
        }
        w.dirty = false;
    }

    /// A register of the pool for a value used after `at`: a free one, or
    /// the one whose word is used last, whose value goes home first.
    fn allocate(&mut self, at: u32) -> Reg {
        if let Some(reg) = POOL
            .iter()
            .find(|reg| self.owner[usize::from(reg.0)].is_none())
        {
            return *reg;
        }
        let mut best: Option<(Reg, u32)> = None;
        for reg in POOL {
            if self.pinned & (1 << reg.0) != 0 {
                continue;
            }
            let Some(word) = self.owner[usize::from(reg.0)] else {
                continue;
            };
            let next = self.next_use(word, at).unwrap_or(u32::MAX);
            if best.is_none_or(|(_, far)| next > far) {
                best = Some((reg, next));
            }
        }
        let (reg, _) = best.expect("at most three registers of the pool are pinned");
        let word = self.owner[usize::from(reg.0)].expect("an owned register");
        self.spill(word);
        reg
    }

    /// Put the value of `word` back to its home and free its register.
    fn spill(&mut self, word: Slot) {
        let w = self.words[usize::from(word)];
        if let Some(reg) = w.reg
            && w.dirty
        {
            self.asm.store(Self::frame(word), reg);
            self.words[usize::from(word)].home = Home::Frame;
        }
        self.unbind(word);
    }

    fn bind(&mut self, word: Slot, reg: Reg, dirty: bool) {
        self.owner[usize::from(reg.0)] = Some(word);
        let w = &mut self.words[usize::from(word)];
        w.reg = Some(reg);
        w.dirty = dirty;
        if dirty {
            w.home = Home::Frame;
        }
    }

    /// The memory that holds the value of a word that is in no register.
    fn memory(&self, word: Slot) -> Rm {
        match self.words[usize::from(word)].home {
            Home::Slot(offset) => Rm::Mem(R15, offset),
            Home::Frame | Home::Const(_) => Self::frame(word),
        }
    }

    /// The operand `word` of the operation at `at`, pinned to its register
    /// until the operation ends. A word that is read again later goes into
    /// a register.
    fn value(&mut self, word: Slot, at: u32) -> Val {
        let w = self.words[usize::from(word)];
        if let Home::Const(value) = w.home {
            return Val::Imm(value);
        }
        if let Some(reg) = w.reg {
            self.pinned |= 1 << reg.0;
            return Val::Reg(reg);
        }
        let memory = self.memory(word);
        if self.next_use(word, at).is_none() {
            return Val::Mem(memory);
        }
        let reg = self.allocate(at);
        self.asm.mov(reg, memory);
        self.bind(word, reg, false);
        self.pinned |= 1 << reg.0;
        Val::Reg(reg)
    }

    /// The value as a register or memory: a constant goes into `scratch`.
    fn rm(&mut self, value: Val, scratch: Reg) -> Rm {
        match value {
            Val::Reg(reg) => Rm::Reg(reg),
            Val::Mem(memory) => memory,
            Val::Imm(value) => {
                self.asm.mov_imm(scratch, value);
                Rm::Reg(scratch)
            }
        }
    }

    /// The value in a register: `scratch` unless it is in one.
    fn reg(&mut self, value: Val, scratch: Reg) -> Reg {
        match value {
            Val::Reg(reg) => reg,
            other => {
                let rm = self.rm(other, scratch);
                self.asm.mov(scratch, rm);
                scratch
            }
        }
    }

    fn load(&mut self, dst: Reg, value: Val) {
        match value {
            Val::Reg(reg) => self.asm.mov(dst, Rm::Reg(reg)),
            Val::Mem(memory) => self.asm.mov(dst, memory),
            Val::Imm(value) => self.asm.mov_imm(dst, value),
        }
    }

    /// The result of the operation at `at` is in RAX: free the registers of
    /// the operands that are not read again, and give `dst` a register when
    /// it is read later.
    fn define(&mut self, dst: Slot, reads: &[Slot], at: u32) {
        self.release(reads, at);
        self.unbind(dst);
        self.words[usize::from(dst)].home = Home::Frame;
        if self.next_use(dst, at).is_none() {
            return;
        }
        let reg = self.allocate(at);
        self.asm.mov(reg, Rm::Reg(RAX));
        self.bind(dst, reg, true);
    }

    /// Whether the operand `word`, whose value is `value`, is in a register
    /// that nothing reads after `at`: the result can be computed in it.
    fn reusable(&mut self, word: Slot, value: Val, at: u32) -> bool {
        matches!(value, Val::Reg(_)) && self.next_use(word, at).is_none()
    }

    /// The register of the pool that the result of the operation at `at`
    /// is computed in, starting from the value of its operand `word`: the
    /// register of that operand when nothing reads it later, else a new
    /// one with a copy of it. So the result needs no move out of RAX. The
    /// other operands of the operation are pinned already, and stay where
    /// they are.
    fn target(&mut self, word: Slot, value: Val, at: u32) -> Reg {
        if let Val::Reg(reg) = value
            && self.next_use(word, at).is_none()
        {
            return reg;
        }
        let reg = self.allocate(at);
        self.load(reg, value);
        reg
    }

    /// The result of the operation at `at` is in `reg`, from `target`: free
    /// the registers of the operands that are not read again, and give
    /// `reg` to `dst`, which is read later.
    fn define_in(&mut self, dst: Slot, reads: &[Slot], at: u32, reg: Reg) {
        self.release(reads, at);
        self.unbind(dst);
        debug_assert!(self.owner[usize::from(reg.0)].is_none(), "a free target");
        self.bind(dst, reg, true);
    }

    fn release(&mut self, reads: &[Slot], at: u32) {
        self.pinned = 0;
        for word in reads {
            if self.next_use(*word, at).is_none() {
                self.unbind(*word);
            }
        }
    }

    /// The instructions that make the frame hold the value of `word`, from
    /// where `w` says that it is. They change no register but RDX.
    fn home_code(asm: &mut Asm, word: Slot, w: Word) {
        match (w.reg, w.home) {
            (_, Home::Const(_)) => {}
            (Some(reg), Home::Frame) if w.dirty => asm.store(Self::frame(word), reg),
            (Some(reg), Home::Slot(_)) => asm.store(Self::frame(word), reg),
            (Some(_), Home::Frame) | (None, Home::Frame) => {}
            (None, Home::Slot(offset)) => {
                asm.mov(RDX, Rm::Mem(R15, offset));
                asm.store(Self::frame(word), RDX);
            }
        }
    }

    /// Make the frame hold the value of `word` from now on.
    fn materialize(&mut self, word: Slot) {
        let w = self.words[usize::from(word)];
        Self::home_code(&mut self.asm, word, w);
        let w = &mut self.words[usize::from(word)];
        if !matches!(w.home, Home::Const(_)) {
            w.home = Home::Frame;
            w.dirty = false;
        }
    }

    /// In a frame that blocks share, put those of `words` that are constants
    /// into it, for the thunk or a function that reads them there. The code
    /// changes no register but RDX.
    fn home_constants(&mut self, words: &[Slot]) {
        if self.shape.shared.is_none() {
            return;
        }
        for word in words {
            let Home::Const(value) = self.words[usize::from(*word)].home else {
                continue;
            };
            match i32::try_from(value as i64) {
                Ok(value) => self.asm.store_imm(Self::frame(*word), value),
                Err(_) => {
                    self.asm.mov_imm(RDX, value);
                    self.asm.store(Self::frame(*word), RDX);
                }
            }
        }
    }

    /// The number by which the thunk names the operation `index`.
    fn number(&self, index: usize) -> u64 {
        match self.shape.shared {
            Some(numbers) => numbers.get(index).copied().unwrap_or(u32::MAX).into(),
            None => index as u64,
        }
    }

    /// The registers of the pool that hold a word and that a call does not
    /// keep.
    fn live_caller_saved(&self) -> Saved {
        let mut saved = Saved {
            regs: [RAX; CALLER_SAVED.len()],
            len: 0,
        };
        for (place, reg) in CALLER_SAVED.into_iter().enumerate() {
            if self.defect == Defect::CallForgets(place as u8) {
                continue;
            }
            if self.owner[usize::from(reg.0)].is_some() {
                saved.regs[saved.len] = reg;
                saved.len += 1;
            }
        }
        saved
    }

    /// Call the thunk for the operation `index`, keeping `saved`. RAX holds
    /// what it returns.
    fn call_thunk(&mut self, index: u64, saved: &[Reg]) {
        self.call_function(None, index, saved);
    }

    /// Call `function`, or the thunk of the context, with `argument`,
    /// keeping `saved`. RAX holds what it returns.
    fn call_function(&mut self, function: Option<u64>, argument: u64, saved: &[Reg]) {
        let tag = self.shape.chain.map(|chain| chain.tag);
        let asm = &mut self.asm;
        for reg in saved {
            asm.push(*reg);
        }
        // The body runs with RSP at a multiple of 16.
        let pad = saved.len() % 2 == 1;
        if pad {
            asm.alu_imm(Alu::Sub, Rm::Reg(RSP), 8);
        }
        asm.mov(RDI, Rm::Mem(R13, CONTEXT_ENV));
        asm.mov_imm(RSI, argument);
        match tag {
            Some(tag) => asm.mov_imm(RDX, tag),
            None => asm.mov(RDX, Rm::Mem(R13, CONTEXT_BLOCK)),
        }
        match function {
            Some(function) => {
                asm.mov_imm(RAX, function);
                asm.call_indirect(Rm::Reg(RAX));
            }
            None => asm.call_indirect(Rm::Mem(R13, CONTEXT_THUNK)),
        }
        if pad {
            asm.alu_imm(Alu::Add, Rm::Reg(RSP), 8);
        }
        for reg in saved.iter().rev() {
            asm.pop(*reg);
        }
    }

    /// Where the value of `word` is now. Unlike `value` it emits nothing and
    /// gives the word no register.
    fn place(&self, word: Slot) -> Val {
        let w = self.words[usize::from(word)];
        match (w.home, w.reg) {
            (Home::Const(value), _) => Val::Imm(value),
            (_, Some(reg)) => Val::Reg(reg),
            _ => Val::Mem(self.memory(word)),
        }
    }

    /// Put `sources` into the argument registers, in their order. A source can
    /// be in an argument register itself: a move waits until no other one
    /// reads its target, and RAX holds one value of a cycle.
    fn move_arguments(asm: &mut Asm, sources: &[Val]) {
        let mut moves = [None; ARGUMENT_REGISTERS.len()];
        for ((slot, source), target) in moves.iter_mut().zip(sources).zip(ARGUMENT_REGISTERS) {
            if let Val::Reg(source) = *source
                && source != target
            {
                *slot = Some((target, source));
            }
        }
        while let Some((target, _)) = moves.iter().flatten().next().copied() {
            let free = moves.iter().position(|one| {
                one.is_some_and(|(target, _)| {
                    !moves.iter().flatten().any(|(_, source)| *source == target)
                })
            });
            match free.and_then(|at| moves[at].take()) {
                Some((target, source)) => asm.mov(target, Rm::Reg(source)),
                None => {
                    asm.mov(RAX, Rm::Reg(target));
                    for (_, source) in moves.iter_mut().flatten() {
                        if *source == target {
                            *source = RAX;
                        }
                    }
                }
            }
        }
        // R14 and R15, the bases of the memory, are no argument registers.
        for (source, target) in sources.iter().zip(ARGUMENT_REGISTERS) {
            match *source {
                Val::Reg(_) => {}
                Val::Mem(memory) => asm.mov(target, memory),
                Val::Imm(value) => asm.mov_imm(target, value),
            }
        }
    }

    /// Call the pure helper of `registers` with the words of its arguments
    /// in the argument registers, straight from where they are (3e DESIGN.md
    /// J13, card #3170), and a seventh on the stack, as the operation at `at`. What it gives stays in RAX
    /// and RDX. The words that are read after the call and that are in RBX,
    /// RBP or R12 stay there, as the function keeps these, and those in RSI,
    /// RDI and R8 to R11 are pushed. R13, R14 and R15 are kept by the
    /// function too.
    fn call_registers(&mut self, registers: &Registers, reads: &[Slot], at: u32) {
        let mut sources = [Val::Imm(0); ARGUMENT_REGISTERS.len() + 1];
        let sources = &mut sources[..registers.args.len()];
        for (source, word) in sources.iter_mut().zip(&registers.args) {
            *source = self.place(*word);
        }
        let in_registers = sources.len().min(ARGUMENT_REGISTERS.len());
        let (sources, stacked) = sources.split_at(in_registers);
        // No code between here and the moves writes a register of the pool.
        self.release(reads, at);
        let saved = self.live_caller_saved();
        let saved = saved.as_slice();
        let asm = &mut self.asm;
        for reg in saved {
            asm.push(*reg);
        }
        let pad = (saved.len() + stacked.len()) % 2 == 1;
        if pad {
            asm.alu_imm(Alu::Sub, Rm::Reg(RSP), 8);
        }
        for source in stacked {
            let reg = match *source {
                Val::Reg(reg) => reg,
                Val::Mem(memory) => {
                    asm.mov(RAX, memory);
                    RAX
                }
                Val::Imm(value) => {
                    asm.mov_imm(RAX, value);
                    RAX
                }
            };
            asm.push(reg);
        }
        Self::move_arguments(asm, sources);
        asm.mov_imm(RAX, registers.function);
        asm.call_indirect(Rm::Reg(RAX));
        let own = 8 * (stacked.len() + usize::from(pad)) as i32;
        if own != 0 {
            asm.alu_imm(Alu::Add, Rm::Reg(RSP), own);
        }
        for reg in saved.iter().rev() {
            asm.pop(*reg);
        }
    }

    /// An operation that runs through the thunk, or through the function
    /// that its `Effect` names.
    fn effect(&mut self, index: usize, reads: &[Slot], writes: &[Slot]) {
        let op = self.shape.ops[index];
        let shape = self.shape;
        let call = if op.code == Code::Call {
            shape.calls.get(op.imm as usize)
        } else {
            None
        };
        if call.is_some_and(|call| call.fence) {
            self.asm.mfence();
            return;
        }
        if let Some(access) = call.and_then(|call| call.state)
            && self.state_access(access, reads, writes, index as u32)
        {
            return;
        }
        let direct = call.and_then(|call| call.direct);
        let registers = call
            .and_then(|call| call.registers.as_ref())
            .filter(|registers| registers.fits(reads, writes));
        let at = index as u32;
        if let Some(registers) = registers {
            self.call_registers(registers, reads, at);
            // One word stays in a register, two go to the frame.
            if let [result] = writes {
                self.define(*result, reads, at);
                return;
            }
            for (word, reg) in writes.iter().zip([RAX, RDX]) {
                self.unbind(*word);
                self.words[usize::from(*word)].home = Home::Frame;
                self.asm.store(Self::frame(*word), reg);
            }
            return;
        }
        for word in reads {
            self.materialize(*word);
        }
        self.release(reads, at);
        for word in writes {
            self.unbind(*word);
            self.words[usize::from(*word)].home = Home::Frame;
        }
        let saved = self.live_caller_saved();
        let own: &[Slot] = match op.code {
            Code::Access => &shape.accesses[op.imm as usize].reads,
            Code::Call => &shape.calls[op.imm as usize].reads,
            Code::Generic => reads,
            Code::StorePair => &[op.a, op.b, op.dst],
            Code::Store1 | Code::Store2 | Code::Store4 | Code::Store8 => &[op.a, op.b],
            _ => &[op.a],
        };
        self.home_constants(own);
        match direct {
            Some((function, argument)) => {
                self.call_function(Some(function), argument, saved.as_slice());
            }
            None => self.call_thunk(self.number(index), saved.as_slice()),
        }
        self.asm.test(RAX, RAX);
        self.leave_if(Cond::Ne);
    }

    /// Make `access` in place of the call of the operation at `at`. `false`:
    /// it does not fit what the call writes, and nothing is emitted.
    fn state_access(
        &mut self,
        access: StateAccess,
        reads: &[Slot],
        writes: &[Slot],
        at: u32,
    ) -> bool {
        match (access, writes) {
            (
                StateAccess::Load {
                    offset,
                    bytes,
                    shift,
                },
                [result],
            ) => {
                if self.next_use(*result, at).is_some() {
                    self.asm.load_sized(RAX, Rm::Mem(R15, offset), bytes);
                    if shift != 0 {
                        self.asm.shift_imm(Shift::Shl, RAX, shift);
                    }
                }
                self.define(*result, reads, at);
                true
            }
            (StateAccess::SetBits { offset, bits }, [result])
                if self.next_use(*result, at).is_none() =>
            {
                self.asm.or_byte_imm(Rm::Mem(R15, offset), bits);
                self.define(*result, reads, at);
                true
            }
            (StateAccess::SetByte { offset, value }, [result])
                if self.next_use(*result, at).is_none() =>
            {
                self.asm.store_byte_imm(Rm::Mem(R15, offset), value);
                self.define(*result, reads, at);
                true
            }
            (StateAccess::Store { offset, value }, [result])
                if reads.contains(&value) && self.next_use(*result, at).is_none() =>
            {
                let value = self.value(value, at);
                let value = self.reg(value, RAX);
                self.asm.store(Rm::Mem(R15, offset), value);
                self.define(*result, reads, at);
                true
            }
            _ => false,
        }
    }

    /// Whether `lazy` describes the call at `index` as the block holds it:
    /// its words are those that the call reads and writes, and the word of
    /// its condition is the constant that its forms are for.
    fn lazy_fits(&self, lazy: &LazyCondition, reads: &[Slot], writes: &[Slot]) -> bool {
        let words = self.words.len();
        [lazy.kind, lazy.a, lazy.b, lazy.code, lazy.result]
            .iter()
            .all(|word| usize::from(*word) < words)
            && [lazy.kind, lazy.a, lazy.b, lazy.code]
                .iter()
                .all(|word| reads.contains(word))
            && writes == [lazy.result]
            && self.words[usize::from(lazy.code)].home == Home::Const(lazy.code_value)
    }

    /// The form of a test of the record whose operands are `a` and `b`: 0
    /// or 1 in RAX. It uses RCX and RDX.
    fn flag_test(&mut self, test: FlagTest, a: Val, b: Val) {
        let setcc = |asm: &mut Asm, cond: Cond| asm.setcc_al(cond);
        match test {
            FlagTest::Always(holds) => self.asm.mov_imm(RAX, u64::from(holds)),
            FlagTest::Table(mask) => {
                self.load(RCX, a);
                self.asm.alu_imm(Alu::And, Rm::Reg(RCX), 15);
                self.asm.mov_imm(RAX, u64::from(mask));
                self.asm.shift_cl(Shift::Shr, RAX);
                self.asm.alu_imm(Alu::And, Rm::Reg(RAX), 1);
            }
            FlagTest::Host {
                operation,
                wide,
                cond,
            } => {
                // The moves first, then the `xor` that clears RAX, then the
                // operation whose flags the `setcc` reads.
                match operation {
                    FlagOperation::Sub => {
                        let left = self.reg(a, RDX);
                        let right = self.rm(b, RCX);
                        self.asm.xor32(RAX, RAX);
                        if wide {
                            self.asm.alu(Alu::Cmp, left, right);
                        } else {
                            self.asm.alu32(Alu::Cmp, left, right);
                        }
                    }
                    FlagOperation::Add => {
                        self.load(RDX, a);
                        let right = self.rm(b, RCX);
                        self.asm.xor32(RAX, RAX);
                        if wide {
                            self.asm.alu(Alu::Add, RDX, right);
                        } else {
                            self.asm.alu32(Alu::Add, RDX, right);
                        }
                    }
                    FlagOperation::Test => {
                        let left = self.reg(a, RDX);
                        self.asm.xor32(RAX, RAX);
                        if wide {
                            self.asm.test(left, left);
                        } else {
                            self.asm.test32(left, left);
                        }
                    }
                }
                setcc(&mut self.asm, cond);
            }
        }
    }

    /// A helper call that is a condition of a lazy flag record (H8c): the
    /// kind is compared with each kind that has a form, whose form then
    /// runs inline. Any other kind goes to a stub that calls the thunk, as
    /// `effect` does, and reads the result from the frame.
    fn lazy_condition(&mut self, index: usize, lazy: &LazyCondition, reads: &[Slot]) {
        let at = index as u32;
        if self.next_use(lazy.result, at).is_none() {
            // A pure call that nothing reads.
            self.release(reads, at);
            self.unbind(lazy.result);
            self.words[usize::from(lazy.result)].home = Home::Frame;
            return;
        }
        self.lazy += 1;
        let kind = self.value(lazy.kind, at);
        let a = self.value(lazy.a, at);
        let b = self.value(lazy.b, at);
        let done = self.asm.label();
        let stub = self.asm.label();
        match kind {
            Val::Imm(kind) => match lazy.cases.iter().find(|(k, _)| *k == kind) {
                Some((_, test)) => self.flag_test(*test, a, b),
                None => self.asm.jmp(stub),
            },
            kind => {
                let kind = self.rm(kind, RCX);
                for (value, test) in lazy.cases.iter() {
                    let next = self.asm.label();
                    match i32::try_from(*value as i64) {
                        Ok(value) => self.asm.alu_imm(Alu::Cmp, kind, value),
                        Err(_) => {
                            self.asm.mov_imm(RDX, *value);
                            match kind {
                                Rm::Reg(reg) => self.asm.alu(Alu::Cmp, reg, Rm::Reg(RDX)),
                                memory => self.asm.alu(Alu::Cmp, RDX, memory),
                            }
                        }
                    }
                    self.asm.jcc(Cond::Ne, next);
                    self.flag_test(*test, a, b);
                    self.asm.jmp(done);
                    self.asm.bind(next);
                }
                self.asm.jmp(stub);
            }
        }
        self.asm.bind(done);
        self.asm.cold(true);
        self.asm.bind(stub);
        for word in reads {
            let w = self.words[usize::from(*word)];
            Self::home_code(&mut self.asm, *word, w);
        }
        self.home_constants(reads);
        let saved = self.live_caller_saved();
        self.call_thunk(self.number(index), saved.as_slice());
        self.asm.test(RAX, RAX);
        self.leave_if(Cond::Ne);
        self.asm.mov(RAX, Self::frame(lazy.result));
        self.asm.jmp(done);
        self.asm.cold(false);
        self.define(lazy.result, reads, at);
    }

    /// A guard: on the inline path nothing happens. When its condition does
    /// not hold, a stub puts the words of its leave into the frame and asks
    /// the thunk, which leaves the block or lets it go on.
    fn guard(&mut self, index: usize, op: &Op, reads: &[Slot], fusion: Option<Fusion>) {
        let at = index as u32;
        let stub = self.asm.label();
        let back = self.asm.label();
        let mut all = std::mem::take(&mut self.all);
        all.clear();
        all.extend_from_slice(reads);
        if let Some(fusion) = fusion {
            // The guard reads the flags of the comparison before it (H8a).
            all.extend(fusion.words());
            let left = self.operand(fusion.left, at);
            let right = self.operand(fusion.right, at);
            match self.compare(fusion, left, right) {
                Ok(cond) => {
                    let fail = if op.aux != 0 { cond.inverse() } else { cond };
                    self.asm.jcc(fail, stub);
                }
                Err(holds) => {
                    if holds != (op.aux != 0) {
                        self.asm.jmp(stub);
                    }
                }
            }
        } else {
            let condition = self.value(op.a, at);
            // The guard fails where the condition is zero and it expects a
            // value that is not, or the other way.
            let fail = if op.aux != 0 { Cond::E } else { Cond::Ne };
            self.guard_test(condition, fail, op, stub);
        }
        self.asm.bind(back);
        // The stub, with the places of the words as they are here.
        self.asm.cold(true);
        self.asm.bind(stub);
        if let Some(index) = self.native_side(op) {
            let shape = self.shape;
            self.side_exit(&shape.sides[index], at as usize);
            self.asm.cold(false);
            self.release(&all, at);
            self.all = all;
            return;
        }
        for word in reads {
            let w = self.words[usize::from(*word)];
            Self::home_code(&mut self.asm, *word, w);
        }
        // Those of the leave too: the address of an alignment fault, which
        // the thunk reads, is one of them.
        self.home_constants(reads);
        if fusion.is_some() {
            // The thunk reads the condition: the value that fails.
            self.asm
                .store_imm(Self::frame(op.a), i32::from(op.aux == 0));
        }
        let saved = self.live_caller_saved();
        self.call_thunk(self.number(index), saved.as_slice());
        self.asm.test(RAX, RAX);
        self.leave_if(Cond::Ne);
        self.asm.jmp(back);
        self.asm.cold(false);
        self.release(&all, at);
        self.all = all;
    }

    /// The side exit (J14) that the guard `op` leaves through, when its
    /// stub can leave to the next block itself: the block chains, its PC
    /// has a slot, the target is in its page, and a jump that can be
    /// linked is left for it and for the two of the end. A block with the
    /// jump cache alone needs only the slot (macos-m1 card #3145).
    fn native_side(&self, op: &Op) -> Option<usize> {
        let shape = self.shape;
        let chain = shape.chain.filter(|chain| chain.sites || chain.jumps)?;
        shape.next?;
        let index = shape
            .sides
            .iter()
            .position(|side| u64::from(side.leave) == op.imm)?;
        if !chain.sites {
            return Some(index);
        }
        let target = i64::from(chain.page_offset) + shape.sides[index].distance as i64;
        ((0..4096).contains(&target) && self.sites.len() + 2 < SITES).then_some(index)
    }

    /// The stub of a side exit (J14): the outputs from where their words
    /// are, the PC, the instructions that did not run, and a jump that the
    /// owner links. The outputs go to the state straight from where their
    /// words are (`write_state`, card #1213): only an input that an output
    /// would write over goes through the frame.
    fn side_exit(&mut self, side: &Side, at: usize) {
        let (Some(next), Some(chain)) = (self.shape.next, self.shape.chain) else {
            return;
        };
        // The head counted the inlined accesses of the whole block (H7).
        let memory = self.shape.memory;
        let after = self.shape.ops[at + 1..]
            .iter()
            .filter(|op| inline_access(op, memory).is_some())
            .count();
        if after != 0 && self.counting {
            self.asm
                .alu_imm(Alu::Sub, Rm::Mem(R13, CONTEXT_ACCESSES), after as i32);
        }
        self.write_state(&side.outputs);
        let pc = i32::try_from(u64::from(next.pc) * 16).unwrap_or(i32::MAX);
        let distance = side.distance as i64 as i32;
        if distance != 0 {
            self.asm.alu_imm(Alu::Add, Rm::Mem(R15, pc), distance);
        }
        if side.skipped != 0 {
            self.asm
                .alu_imm(Alu::Add, Rm::Mem(R13, CONTEXT_REFUND), side.skipped as i32);
        }
        if !chain.sites {
            self.asm.mov(RAX, Rm::Mem(R15, pc));
            self.look_up(chain, chain.side_key);
            return;
        }
        let jump = self.asm.label();
        let stub = self.asm.label();
        self.count(CONTEXT_CHAINED);
        self.linkable_jump(jump, stub);
        self.asm.bind(stub);
        self.asm.mov_imm(RAX, CHAIN + self.sites.len() as u64);
        self.leave();
        self.sites.push((jump, stub));
    }

    /// Leave the block with the exit code in RAX. A block that chains goes
    /// through its one piece of cold code that names it to the owner
    /// (`name_and_leave`, card #3133): RCX is lost.
    fn leave(&mut self) {
        match self.leave {
            Some(label) => self.asm.jmp(label),
            None => self.asm.jmp_absolute(self.common.exit),
        }
    }

    /// `leave` where `cond` holds.
    fn leave_if(&mut self, cond: Cond) {
        match self.leave {
            Some(label) => self.asm.jcc(cond, label),
            None => self.asm.jcc_absolute(cond, self.common.exit),
        }
    }

    /// The code that `leave` goes to: `Context::block` gets the tag of the
    /// block, and the block leaves.
    fn name_and_leave(&mut self) {
        if let (Some(label), Some(chain)) = (self.leave, self.shape.chain) {
            self.asm.cold(true);
            self.asm.bind(label);
            self.asm.mov_imm(RCX, chain.tag);
            self.asm.store(Rm::Mem(R13, CONTEXT_BLOCK), RCX);
            self.asm.jmp_absolute(self.common.exit);
            self.asm.cold(false);
        }
    }

    /// Add one to the count at `offset` of the context, with `Jit::counting`.
    fn count(&mut self, offset: i32) {
        if self.counting {
            self.asm.alu_imm(Alu::Add, Rm::Mem(R13, offset), 1);
        }
    }

    /// The jump `jump` to `stub`, which the owner of the block links. Its
    /// displacement is inside eight aligned bytes, so that a link and an
    /// unlink are one store that a CPU which runs the jump sees whole (card
    /// #3130, rule L1 of card #3124).
    fn linkable_jump(&mut self, jump: crate::asm::Label, stub: crate::asm::Label) {
        if self.align_jumps {
            self.asm.align_jump();
        }
        self.asm.bind(jump);
        self.asm.jmp(stub);
    }

    /// The test of a guard on the word of its condition.
    fn guard_test(&mut self, condition: Val, fail: Cond, op: &Op, stub: crate::asm::Label) {
        match condition {
            Val::Imm(value) => {
                if (value != 0) != (op.aux != 0) {
                    self.asm.jmp(stub);
                }
            }
            Val::Reg(reg) => {
                self.asm.test(reg, reg);
                self.asm.jcc(fail, stub);
            }
            Val::Mem(memory) => {
                self.asm.alu_imm(Alu::Cmp, memory, 0);
                self.asm.jcc(fail, stub);
            }
        }
    }

    /// The value of an operand of a fused comparison at `at`.
    fn operand(&mut self, operand: Operand, at: u32) -> Val {
        match operand {
            Operand::Word(word) => self.value(word, at),
            Operand::Imm(value) => Val::Imm(value),
        }
    }

    /// Set the host flags of the comparison `fusion` of `left` and `right`,
    /// and give the condition that holds where the comparison does. With
    /// two constants it emits nothing and gives whether it holds. It uses
    /// RCX as its scratch, and no other.
    fn compare(&mut self, fusion: Fusion, left: Val, right: Val) -> Result<Cond, bool> {
        let wide = fusion.wide;
        let cond = fusion.cond;
        if fusion.test {
            return self.test_flags(fusion, left, right);
        }
        let fits = |value: u64| !wide || i32::try_from(value as i64).is_ok();
        let cmp = |asm: &mut Asm, left: Reg, right: Rm| {
            if wide {
                asm.alu(Alu::Cmp, left, right);
            } else {
                asm.alu32(Alu::Cmp, left, right);
            }
        };
        match (left, right) {
            (Val::Imm(a), Val::Imm(b)) => {
                let (cf, zf, sf, of) = sub_flags(a, b, wide);
                Err(cond.holds(cf, zf, sf, of))
            }
            (left, Val::Imm(value)) if fits(value) => {
                let left = self.reg(left, RCX);
                if value == 0 {
                    // The flags of `test` are those of `cmp` with zero.
                    if wide {
                        self.asm.test(left, left);
                    } else {
                        self.asm.test32(left, left);
                    }
                } else if wide {
                    self.asm.alu_imm(Alu::Cmp, Rm::Reg(left), value as i32);
                } else {
                    self.asm.alu_imm32(Alu::Cmp, Rm::Reg(left), value as u32);
                }
                Ok(cond)
            }
            (Val::Imm(value), right) if fits(value) => {
                let swapped = Fusion {
                    cond: cond.swapped().expect("an order"),
                    ..fusion
                };
                self.compare(swapped, right, Val::Imm(value))
            }
            (left, Val::Imm(value)) => {
                // A constant that is no immediate, against a register or
                // memory.
                self.asm.mov_imm(RCX, value);
                match left {
                    Val::Reg(reg) => {
                        cmp(&mut self.asm, reg, Rm::Reg(RCX));
                        Ok(cond)
                    }
                    other => {
                        let memory = self.rm(other, RCX);
                        cmp(&mut self.asm, RCX, memory);
                        Ok(cond.swapped().expect("an order"))
                    }
                }
            }
            (left, right) => {
                let left = self.reg(left, RCX);
                let right = self.rm(right, RCX);
                cmp(&mut self.asm, left, right);
                Ok(cond)
            }
        }
    }

    /// The flags of `test left, right` for a fused comparison of a
    /// conjunction with zero. It uses RCX as its scratch, and no other.
    fn test_flags(&mut self, fusion: Fusion, left: Val, right: Val) -> Result<Cond, bool> {
        let wide = fusion.wide;
        let test = |asm: &mut Asm, a: Rm, b: Reg| asm.test_rm(a, b, wide);
        match (left, right) {
            (Val::Imm(a), Val::Imm(b)) => {
                let (_, zf, sf, _) = sub_flags(a & b, 0, wide);
                Err(fusion.cond.holds(false, zf, sf, false))
            }
            (Val::Imm(value), other) | (other, Val::Imm(value)) => {
                self.asm.mov_imm(RCX, value);
                let other = self.rm(other, RCX);
                test(&mut self.asm, other, RCX);
                Ok(fusion.cond)
            }
            (left, right) => {
                let left = self.reg(left, RCX);
                let right = self.rm(right, RCX);
                test(&mut self.asm, right, left);
                Ok(fusion.cond)
            }
        }
    }

    /// A `Select` that reads the flags of the comparison before it: the
    /// moves, then `cmp` and `cmov` (H8a).
    fn fused_select(&mut self, index: usize, op: &Op, reads: &[Slot], fusion: Fusion) {
        let at = index as u32;
        let mut all = std::mem::take(&mut self.all);
        all.clear();
        all.extend_from_slice(reads);
        all.extend(fusion.words());
        if self.next_use(op.dst, at).is_none() {
            self.release(&all, at);
            self.all = all;
            self.unbind(op.dst);
            self.words[usize::from(op.dst)].home = Home::Frame;
            return;
        }
        let a = self.value(op.a, at);
        let b = self.value(op.b, at);
        let left = self.operand(fusion.left, at);
        let right = self.operand(fusion.right, at);
        let t = if let (Val::Imm(x), Val::Imm(y)) = (left, right) {
            let holds = self.compare(fusion, Val::Imm(x), Val::Imm(y)) == Err(true);
            let (word, value) = if holds { (op.a, a) } else { (op.b, b) };
            self.target(word, value, at)
        } else {
            // Every move comes before the comparison: a move of zero is an
            // `xor`, which writes the flags. The result is computed in the
            // register of `b` when nothing reads `b` later; the comparison
            // reads its operands first, so it may be one of them.
            let rm = self.rm(a, RDX);
            let t = self.target(op.b, b, at);
            match self.compare(fusion, left, right) {
                Ok(cond) => self.asm.cmov(cond, t, rm),
                Err(_) => unreachable!("two constants are handled above"),
            }
            t
        };
        self.define_in(op.dst, &all, at, t);
        self.all = all;
    }

    /// The words that a stub puts into the frame: those of `reads`, from
    /// where they are now. The code changes no register but RDX.
    fn home_all(&mut self, reads: &[Slot]) {
        for word in reads {
            let w = self.words[usize::from(*word)];
            Self::home_code(&mut self.asm, *word, w);
        }
    }

    /// The thunk for `request` of the operation `index`, keeping the
    /// registers of the pool. With `leaves`, a value other than 0 leaves
    /// the block.
    fn thunk(&mut self, index: usize, request: u64, leaves: bool) {
        let saved = self.live_caller_saved();
        self.call_thunk(self.number(index) | request, saved.as_slice());
        if leaves {
            self.asm.test(RAX, RAX);
            self.leave_if(Cond::Ne);
        }
    }

    /// `dst = x + y` in 64 bits, with a `lea` where both are registers or
    /// one is a register and the other a displacement. `scratch` holds a
    /// constant that is no immediate. It is not `dst`.
    fn sum(&mut self, dst: Reg, x: Val, y: Val, scratch: Reg) {
        let disp = |value: u64| i32::try_from(value as i64).ok();
        match (x, y) {
            (Val::Reg(base), Val::Imm(value)) | (Val::Imm(value), Val::Reg(base))
                if disp(value).is_some() =>
            {
                self.asm.lea(dst, base, disp(value).unwrap_or(0));
            }
            (Val::Reg(base), Val::Reg(index)) => self.asm.lea_index(dst, base, index, 0),
            (Val::Imm(a), Val::Imm(b)) => self.asm.mov_imm(dst, a.wrapping_add(b)),
            (x, y) => {
                self.load(dst, x);
                match y {
                    Val::Imm(value) if disp(value).is_some() => {
                        self.asm
                            .alu_imm(Alu::Add, Rm::Reg(dst), disp(value).unwrap_or(0));
                    }
                    Val::Imm(value) => {
                        self.asm.mov_imm(scratch, value);
                        self.asm.alu(Alu::Add, dst, Rm::Reg(scratch));
                    }
                    Val::Reg(reg) => self.asm.alu(Alu::Add, dst, Rm::Reg(reg)),
                    Val::Mem(memory) => self.asm.alu(Alu::Add, dst, memory),
                }
            }
        }
    }

    /// Put the address of the access `op` into its word of the frame, for
    /// a stub or the thunk, when the access folds an addition (`folds`):
    /// its word is computed nowhere else. It uses RCX and RDX.
    fn home_address(&mut self, op: &Op, address: Address) {
        if let Address::Sum(x, y) = address {
            self.sum(RDX, x, y, RCX);
            self.asm.store(Self::frame(op.a), RDX);
        }
    }

    /// A load or a store of `bytes` bytes over the fast TLB (H7). The
    /// address is the word `a`, or the sum of the two words of the addition
    /// that it folds (`fold`, card #1213), the value of a store the word
    /// `b`, the result of a load the word `dst`, and the leave `imm`. An
    /// access of 16 bytes is a pair of words (`LoadPair`, `StorePair`): the
    /// result in `dst` and the word after it, the value in `b` (low) and
    /// `dst` (high). It hits where its 16 bytes are in one page, and it is
    /// two accesses of 8 bytes of the host. A load of one word that is read
    /// later loads straight into the register of its word. An address in a
    /// register, or a register and a displacement, stays there: the host
    /// address is that register plus the addend of the entry (card #3133).
    /// `Code::Zero` clears the aligned block of its address, and its stub, its miss and
    /// its log take the address as the block gave it (card #3123).
    fn access(
        &mut self,
        index: usize,
        op: &Op,
        reads: &[Slot],
        bytes: u8,
        store: bool,
        fold: Option<(Slot, Slot)>,
    ) {
        let at = index as u32;
        let pair = bytes == 16;
        let logged = self.shape.memory == Memory::Logged;
        let mut all = std::mem::take(&mut self.all);
        all.clear();
        all.extend_from_slice(reads);
        let address = match fold {
            Some((x, y)) => {
                all.extend_from_slice(&[x, y]);
                let x = self.value(x, at);
                let y = self.value(y, at);
                Address::Sum(x, y)
            }
            None => Address::Word(self.value(op.a, at)),
        };
        // The zeroed block: no value, and the aligned block of the address.
        let zero = op.code == Code::Zero;
        let value = (store && !zero).then(|| self.value(op.b, at));
        let high = (store && pair).then(|| self.value(op.dst, at));
        // The register of the result of a load of one word.
        let result = if !store && !pair && self.next_use(op.dst, at).is_some() {
            self.allocate(at)
        } else {
            RAX
        };
        let miss = self.asm.label();
        let join = self.asm.label();
        // The address: a register and a displacement.
        let near = |value: u64| {
            i32::try_from(value as i64)
                .ok()
                .filter(|value| value.checked_add(i32::from(bytes)).is_some())
        };
        let (base, offset) = match address {
            Address::Word(Val::Reg(reg)) if !zero => (reg, 0),
            Address::Sum(Val::Reg(reg), Val::Imm(value))
            | Address::Sum(Val::Imm(value), Val::Reg(reg))
                if !zero && near(value).is_some() =>
            {
                (reg, near(value).unwrap_or(0))
            }
            Address::Word(value) => {
                self.load(RAX, value);
                (RAX, 0)
            }
            Address::Sum(x, y) => {
                self.sum(RAX, x, y, RDX);
                (RAX, 0)
            }
        };
        // RCX: the entry of the page in the table of the block, or of the
        // lower level for an access with its rights (`USER_ACCESS`). The
        // bits of the place are in the low half of the address.
        if offset == 0 {
            self.asm.mov32(RCX, base);
        } else {
            self.asm.lea32(RCX, base, offset);
        }
        self.asm
            .shift_imm32(Shift::Shr, RCX, (12 - ENTRY_BITS) as u8);
        self.asm
            .alu_imm32(Alu::And, Rm::Reg(RCX), ((ENTRIES - 1) << ENTRY_BITS) as u32);
        let table = match (store, op.aux & USER_ACCESS != 0) {
            (false, false) => CONTEXT_READS,
            (true, false) => CONTEXT_WRITES,
            (false, true) => CONTEXT_USER_READS,
            (true, true) => CONTEXT_USER_WRITES,
        };
        self.asm.alu(Alu::Add, RCX, Rm::Mem(R13, table));
        // The page of the last byte of the access against the tag (N10).
        // The entry is at the place of the page of the first byte, so a tag
        // that equals the page of the last byte is also the page of the
        // first: an access that crosses into the next page misses.
        // The block of `Code::Zero` is inside the page of its address.
        let last = if zero {
            0
        } else {
            offset + i32::from(bytes) - 1
        };
        if last != 0 {
            self.asm.lea(RDX, base, last);
        } else {
            self.asm.mov(RDX, Rm::Reg(base));
        }
        self.asm.shift_imm(Shift::Shr, RDX, 12);
        self.asm.alu(Alu::Cmp, RDX, Rm::Mem(RCX, TAG));
        self.asm.jcc(Cond::Ne, miss);
        if zero {
            self.asm
                .alu_imm(Alu::And, Rm::Reg(RAX), -i32::from(ZERO_BYTES));
        }
        // The host address of the byte at `at`: from RAX alone where it holds
        // the address, else from the base and the addend, in RAX for a store
        // and in RCX, which holds no entry that is read later, for a load.
        let host = |at: i32| match (base, store) {
            (RAX, _) => Rm::Mem(RAX, at),
            (_, true) => Rm::Index(base, RAX, offset + at),
            (_, false) => Rm::Index(base, RCX, offset + at),
        };
        if base == RAX {
            self.asm.alu(Alu::Add, RAX, Rm::Mem(RCX, ADDEND));
        } else {
            let addend = if store { RAX } else { RCX };
            self.asm.mov(addend, Rm::Mem(RCX, ADDEND));
        }
        if zero {
            self.asm.xor32(RDX, RDX);
            for offset in (0..i32::from(ZERO_BYTES)).step_by(8) {
                self.asm.store_sized(Rm::Mem(RAX, offset), RDX, 8);
            }
        }
        if store {
            let parts = [value.map(|value| (0, value)), high.map(|high| (8, high))];
            for (at, part) in parts.into_iter().flatten() {
                let source = match part {
                    Val::Reg(reg) => reg,
                    Val::Mem(memory) => {
                        self.asm.mov(RDX, memory);
                        RDX
                    }
                    Val::Imm(value) => {
                        self.asm.mov_imm(RDX, value);
                        RDX
                    }
                };
                self.asm.store_sized(host(at), source, bytes.min(8));
            }
            // The watch word of the page: watched while a CPU holds code of
            // it or the GPU model keeps an image of it.
            let watched = self.asm.label();
            let back = self.asm.label();
            self.asm.mov(RCX, Rm::Mem(RCX, WATCH));
            self.asm.test_byte_imm(Rm::Mem(RCX, 0), WATCH_BITS);
            self.asm.jcc(Cond::Ne, watched);
            self.asm.bind(back);
            if logged {
                let words = [op.a, op.b, op.dst];
                let words = &words[..match (pair, zero) {
                    (true, _) => 3,
                    (false, false) => 2,
                    (false, true) => 1,
                }];
                self.home_all(words);
                self.home_constants(words);
                self.home_address(op, address);
                self.thunk(index, LOGGED, false);
            }
            self.asm.cold(true);
            self.asm.bind(watched);
            self.home_all(&[op.a]);
            self.home_constants(&[op.a]);
            self.home_address(op, address);
            self.thunk(index, WATCHED, false);
            self.asm.jmp(back);
            self.asm.cold(false);
        } else if pair {
            // The word whose address needs the register that it loads into
            // is loaded last.
            if base == RAX {
                self.asm.mov(RCX, host(8));
                self.asm.mov(RAX, host(0));
            } else {
                self.asm.mov(RAX, host(0));
                self.asm.mov(RCX, host(8));
            }
            if logged {
                self.asm.store(Self::frame(op.dst), RAX);
                self.asm.store(Self::frame(op.dst + 1), RCX);
                self.home_all(&[op.a]);
                self.home_constants(&[op.a]);
                self.home_address(op, address);
                self.thunk(index, LOGGED, false);
                self.asm.mov(RAX, Self::frame(op.dst));
                self.asm.mov(RCX, Self::frame(op.dst + 1));
            }
        } else {
            self.asm.load_sized(result, host(0), bytes);
            if logged {
                self.asm.store(Self::frame(op.dst), result);
                self.home_all(&[op.a]);
                self.home_constants(&[op.a]);
                self.home_address(op, address);
                self.thunk(index, LOGGED, false);
                self.asm.mov(result, Self::frame(op.dst));
            }
        }
        self.asm.bind(join);
        // The miss, with the places of the words as they are here. The thunk writes the result of a load into its
        // word of the frame.
        self.asm.cold(true);
        self.asm.bind(miss);
        self.home_all(reads);
        let words = [op.a, op.b, op.dst];
        self.home_constants(match (store && !zero, pair) {
            (false, _) => &words[..1],
            (true, false) => &words[..2],
            (true, true) => &words,
        });
        self.home_address(op, address);
        self.thunk(index, MISS, true);
        if !store {
            self.asm.mov(result, Self::frame(op.dst));
            if pair {
                self.asm.mov(RCX, Self::frame(op.dst + 1));
            }
        }
        self.asm.jmp(join);
        self.asm.cold(false);
        if store {
            self.release(&all, at);
        } else if pair {
            self.define_two(
                Place {
                    slot: op.dst,
                    wide: true,
                },
                &all,
                at,
            );
        } else if result != RAX {
            self.define_in(op.dst, &all, at, result);
        } else {
            self.define(op.dst, &all, at);
        }
        self.all = all;
    }

    /// The atomic that the operation `op` is, when the code makes it inline.
    fn inline_atomic(&self, op: &Op) -> Option<Atomic> {
        if op.code != Code::Access || self.shape.memory == Memory::Thunk {
            return None;
        }
        let atomic = self.shape.accesses.get(op.imm as usize)?.atomic?;
        // An owner that keeps the accesses reads the result of each.
        let unread =
            self.shape.memory == Memory::Inline && self.uses[usize::from(atomic.result)].is_empty();
        (unread || atomic.op.gives_old()).then_some(atomic)
    }

    /// An atomic read-modify-write over the fast TLB (`Atomic`). The lookup is
    /// that of a store (`access`). `reads` are the words of the access and of its
    /// leave.
    fn atomic(&mut self, index: usize, atomic: Atomic, reads: &[Slot]) {
        let at = index as u32;
        let bytes = atomic.bytes;
        let compare = atomic.op == AtomicOp::Compare;
        // The words that the thunk reads.
        let own = [atomic.address, atomic.operand, atomic.expected];
        let own = &own[..if compare { 3 } else { 2 }];
        let address = self.value(atomic.address, at);
        let operand = self.value(atomic.operand, at);
        let expected = compare.then(|| self.value(atomic.expected, at));
        // RAX holds the expected value of a compare, so the new one is in a
        // register of the pool. The last register that is taken here.
        let new = match operand {
            Val::Reg(reg) => reg,
            _ if compare => self.allocate(at),
            _ => RAX,
        };
        let miss = self.asm.label();
        let join = self.asm.label();
        let base = self.reg(address, RAX);
        self.asm.mov32(RCX, base);
        self.asm
            .shift_imm32(Shift::Shr, RCX, (12 - ENTRY_BITS) as u8);
        self.asm
            .alu_imm32(Alu::And, Rm::Reg(RCX), ((ENTRIES - 1) << ENTRY_BITS) as u32);
        let table = if atomic.user {
            CONTEXT_USER_WRITES
        } else {
            CONTEXT_WRITES
        };
        self.asm.alu(Alu::Add, RCX, Rm::Mem(R13, table));
        self.asm.lea(RDX, base, i32::from(bytes) - 1);
        self.asm.shift_imm(Shift::Shr, RDX, 12);
        self.asm.alu(Alu::Cmp, RDX, Rm::Mem(RCX, TAG));
        self.asm.jcc(Cond::Ne, miss);
        // The host address, with RAX free for the value.
        self.asm.mov(RDX, Rm::Mem(RCX, ADDEND));
        let host = if base == RAX {
            self.asm.alu(Alu::Add, RDX, Rm::Reg(RAX));
            Rm::Mem(RDX, 0)
        } else {
            Rm::Index(base, RDX, 0)
        };
        match expected {
            Some(expected) => {
                if !matches!(operand, Val::Reg(_)) {
                    self.load(new, operand);
                }
                self.load(RAX, expected);
                self.asm.lock_cmpxchg(host, new, bytes);
            }
            None => {
                self.load(RAX, operand);
                match atomic.op {
                    AtomicOp::Add => self.asm.lock_xadd(host, RAX, bytes),
                    AtomicOp::Clear => {
                        self.asm.not(RAX);
                        self.asm.lock_alu(Alu::And, host, RAX, bytes);
                    }
                    AtomicOp::Xor => self.asm.lock_alu(Alu::Xor, host, RAX, bytes),
                    AtomicOp::Set => self.asm.lock_alu(Alu::Or, host, RAX, bytes),
                    _ => self.asm.xchg(host, RAX, bytes),
                }
            }
        }
        // The bits above the access can be those of the operand, and of 4 bytes
        // only a compare leaves them.
        if atomic.op.gives_old() && (bytes < 4 || bytes == 4 && compare) {
            self.asm.load_sized(RAX, Rm::Reg(RAX), bytes);
        }
        // The watch word, as after a store, and the CPUs that wait.
        let watched = self.asm.label();
        let unwatched = self.asm.label();
        let waited = self.asm.label();
        let done = self.asm.label();
        self.asm.mov(RCX, Rm::Mem(RCX, WATCH));
        self.asm.test_byte_imm(Rm::Mem(RCX, 0), WATCH_BITS);
        self.asm.jcc(Cond::Ne, watched);
        self.asm.bind(unwatched);
        self.asm.mov(RCX, Rm::Mem(R13, CONTEXT_WAITERS));
        self.asm.alu_imm(Alu::Cmp, Rm::Mem(RCX, 0), 0);
        self.asm.jcc(Cond::Ne, waited);
        self.asm.bind(done);
        if self.shape.memory == Memory::Logged {
            self.atomic_done(index, own, atomic.result, LOGGED);
        }
        self.asm.bind(join);
        self.asm.cold(true);
        self.asm.bind(watched);
        self.atomic_done(index, own, atomic.result, WATCHED);
        self.asm.jmp(unwatched);
        // The thunk does not keep RAX.
        self.asm.bind(waited);
        self.asm.store(Self::frame(atomic.result), RAX);
        self.thunk(index, WAITED, false);
        self.asm.mov(RAX, Self::frame(atomic.result));
        self.asm.jmp(done);
        self.asm.bind(miss);
        self.home_all(reads);
        self.home_constants(own);
        self.thunk(index, MISS, true);
        self.asm.mov(RAX, Self::frame(atomic.result));
        self.asm.jmp(join);
        self.asm.cold(false);
        self.define(atomic.result, reads, at);
    }

    /// Ask the thunk for `request` after the atomic `index`, whose result is in
    /// RAX and stays there: its words `own` and its result are in the frame.
    fn atomic_done(&mut self, index: usize, own: &[Slot], result: Slot, request: u64) {
        self.home_all(own);
        self.home_constants(own);
        self.asm.store(Self::frame(result), RAX);
        self.thunk(index, request, false);
        self.asm.mov(RAX, Self::frame(result));
    }

    /// One pure operation of one word, inline. The result is computed in
    /// the register that its word gets (`target`), and the comparisons,
    /// which write AL, in RAX.
    fn pure(&mut self, index: usize, op: &Op, reads: &[Slot]) -> Result<(), Refused> {
        let at = index as u32;
        let width = op.aux;
        let low = |width: u8| u64::MAX >> (64 - u32::from(width));
        if self.next_use(op.dst, at).is_none() && op.code != Code::Widen {
            // Nothing reads the result.
            self.release(reads, at);
            self.unbind(op.dst);
            self.words[usize::from(op.dst)].home = Home::Frame;
            return Ok(());
        }
        let t = match op.code {
            Code::Add | Code::Sub | Code::And | Code::Or | Code::Xor | Code::Mul => {
                let a = self.value(op.a, at);
                let b = self.value(op.b, at);
                // A commutative operation is computed in the register of
                // its second operand when only that one is free after it.
                let swap = op.code != Code::Sub
                    && op.a != op.b
                    && !self.reusable(op.a, a, at)
                    && self.reusable(op.b, b, at);
                let (first, a, b) = if swap { (op.b, b, a) } else { (op.a, a, b) };
                let t = self.target(first, a, at);
                if op.code == Code::Mul {
                    let rm = self.rm(b, RDX);
                    self.asm.imul(t, rm);
                } else {
                    let alu = match op.code {
                        Code::Add if self.defect == Defect::AddSubtracts => Alu::Sub,
                        Code::Add => Alu::Add,
                        Code::Sub => Alu::Sub,
                        Code::And => Alu::And,
                        Code::Or => Alu::Or,
                        _ => Alu::Xor,
                    };
                    self.alu_on(alu, t, b);
                }
                self.mask_on(t, op.imm);
                t
            }
            Code::ShiftLeft | Code::ShiftRight => {
                let shift = if op.code == Code::ShiftLeft {
                    Shift::Shl
                } else {
                    Shift::Shr
                };
                let a = self.value(op.a, at);
                let b = self.value(op.b, at);
                match b {
                    Val::Imm(count) if count < 64 => {
                        let t = self.target(op.a, a, at);
                        self.asm.shift_imm(shift, t, count as u8);
                        self.mask_on(t, op.imm);
                        t
                    }
                    Val::Imm(_) => {
                        let t = self.target(op.a, a, at);
                        self.asm.xor32(t, t);
                        t
                    }
                    _ => {
                        self.load(RCX, b);
                        let t = self.target(op.a, a, at);
                        self.asm.shift_cl(shift, t);
                        // A count of 64 or more gives zero.
                        self.asm.xor32(RDX, RDX);
                        self.asm.alu_imm(Alu::Cmp, Rm::Reg(RCX), 64);
                        self.asm.cmov(Cond::Ae, t, Rm::Reg(RDX));
                        self.mask_on(t, op.imm);
                        t
                    }
                }
            }
            Code::ArithmeticShiftRight => {
                if width == 0 || width > 64 {
                    return Err(Refused::Malformed);
                }
                let a = self.value(op.a, at);
                let b = self.value(op.b, at);
                if !matches!(b, Val::Imm(_)) {
                    self.load(RCX, b);
                }
                let t = self.target(op.a, a, at);
                if width < 64 {
                    self.asm.shift_imm(Shift::Shl, t, 64 - width);
                    self.asm.shift_imm(Shift::Sar, t, 64 - width);
                }
                match b {
                    Val::Imm(count) => {
                        let count = count.min(u64::from(width) - 1) as u8;
                        if count != 0 {
                            self.asm.shift_imm(Shift::Sar, t, count);
                        }
                    }
                    _ => {
                        // The count is at most the width less one.
                        self.asm.mov_imm(RDX, u64::from(width) - 1);
                        self.asm.alu(Alu::Cmp, RCX, Rm::Reg(RDX));
                        self.asm.cmov(Cond::A, RCX, Rm::Reg(RDX));
                        self.asm.shift_cl(Shift::Sar, t);
                    }
                }
                self.mask_on(t, op.imm);
                t
            }
            Code::Equal | Code::NotEqual | Code::Less | Code::LessEqual | Code::IsZero => {
                let a = self.value(op.a, at);
                let b = if op.code == Code::IsZero {
                    Val::Imm(0)
                } else {
                    self.value(op.b, at)
                };
                let left = self.reg(a, RCX);
                self.asm.xor32(RAX, RAX);
                match b {
                    Val::Imm(0) => self.asm.test(left, left),
                    Val::Imm(value) if i32::try_from(value as i64).is_ok() => {
                        self.asm.alu_imm(Alu::Cmp, Rm::Reg(left), value as i32);
                    }
                    other => {
                        let rm = self.rm(other, RDX);
                        self.asm.alu(Alu::Cmp, left, rm);
                    }
                }
                let cond = match op.code {
                    Code::Equal | Code::IsZero => Cond::E,
                    Code::NotEqual => Cond::Ne,
                    Code::Less => Cond::B,
                    _ => Cond::Be,
                };
                self.asm.setcc_al(cond);
                self.define(op.dst, reads, at);
                return Ok(());
            }
            Code::BitNot | Code::Negate => {
                let a = self.value(op.a, at);
                let t = self.target(op.a, a, at);
                if op.code == Code::BitNot {
                    self.asm.not(t);
                } else {
                    self.asm.neg(t);
                }
                self.mask_on(t, op.imm);
                t
            }
            Code::SignExtend => {
                if width == 0 || width > 64 {
                    return Err(Refused::Malformed);
                }
                let a = self.value(op.a, at);
                let t = self.target(op.a, a, at);
                if width < 64 {
                    self.asm.shift_imm(Shift::Shl, t, 64 - width);
                    self.asm.shift_imm(Shift::Sar, t, 64 - width);
                }
                self.mask_on(t, op.imm);
                t
            }
            Code::LeadingZeros
            | Code::TrailingZeros
            | Code::PopCount
            | Code::ReverseBytes
            | Code::ReverseBits => {
                if width == 0 || width > 64 {
                    return Err(Refused::Malformed);
                }
                let available = match op.code {
                    Code::LeadingZeros => self.features.lzcnt,
                    Code::TrailingZeros => self.features.bmi1,
                    Code::PopCount => self.features.popcnt,
                    _ => true,
                };
                if !available {
                    return Err(Refused::Form(op.code));
                }
                let a = self.value(op.a, at);
                let t = self.target(op.a, a, at);
                self.mask_on(t, low(width));
                match op.code {
                    Code::LeadingZeros => {
                        self.asm.lzcnt(t, t);
                        if width < 64 {
                            self.asm
                                .alu_imm(Alu::Sub, Rm::Reg(t), i32::from(64 - width));
                        }
                    }
                    Code::TrailingZeros => {
                        // TZCNT gives 64 for zero: at most the width.
                        self.asm.tzcnt(t, t);
                        self.asm.mov_imm(RDX, u64::from(width));
                        self.asm.alu(Alu::Cmp, t, Rm::Reg(RDX));
                        self.asm.cmov(Cond::A, t, Rm::Reg(RDX));
                    }
                    Code::PopCount => self.asm.popcnt(t, t),
                    Code::ReverseBits => {
                        // The bits of each byte in the opposite order, by
                        // swapping halves of 1, 2 and 4 bits, then the
                        // bytes in the opposite order.
                        for (count, mask) in [
                            (1u8, 0x5555_5555_5555_5555u64),
                            (2, 0x3333_3333_3333_3333),
                            (4, 0x0f0f_0f0f_0f0f_0f0f),
                        ] {
                            self.asm.mov(RCX, Rm::Reg(t));
                            self.asm.shift_imm(Shift::Shr, RCX, count);
                            self.asm.mov_imm(RDX, mask);
                            self.asm.alu(Alu::And, RCX, Rm::Reg(RDX));
                            self.asm.alu(Alu::And, t, Rm::Reg(RDX));
                            self.asm.shift_imm(Shift::Shl, t, count);
                            self.asm.alu(Alu::Or, t, Rm::Reg(RCX));
                        }
                        self.asm.bswap(t);
                        self.asm.shift_imm(Shift::Shr, t, 64 - width);
                    }
                    _ => {
                        self.asm.bswap(t);
                        self.asm.shift_imm(Shift::Shr, t, 64 - width);
                    }
                }
                self.mask_on(t, op.imm);
                t
            }
            Code::Slice => {
                if width >= 64 {
                    return Err(Refused::Malformed);
                }
                let a = self.value(op.a, at);
                let t = self.target(op.a, a, at);
                if width != 0 {
                    self.asm.shift_imm(Shift::Shr, t, width);
                }
                self.mask_on(t, op.imm);
                t
            }
            Code::Concat => {
                if width >= 64 {
                    return Err(Refused::Malformed);
                }
                let a = self.value(op.a, at);
                let b = self.value(op.b, at);
                // The shift writes the register before the `or` reads `b`:
                // a `b` that is `a` must not be in it.
                let t = if op.a == op.b {
                    let t = self.allocate(at);
                    self.load(t, a);
                    t
                } else {
                    self.target(op.a, a, at)
                };
                if width != 0 {
                    self.asm.shift_imm(Shift::Shl, t, width);
                }
                self.alu_on(Alu::Or, t, b);
                self.mask_on(t, op.imm);
                t
            }
            Code::Select => {
                let condition = Slot::try_from(op.imm).map_err(|_| Refused::Malformed)?;
                let a = self.value(op.a, at);
                let b = self.value(op.b, at);
                let c = self.value(condition, at);
                match c {
                    Val::Imm(value) => {
                        let (word, value) = if value != 0 { (op.a, a) } else { (op.b, b) };
                        self.target(word, value, at)
                    }
                    _ => {
                        // Every move comes before the test: a move of zero
                        // is an `xor`, which writes the flags.
                        let c = self.reg(c, RCX);
                        let rm = self.rm(a, RDX);
                        let t = self.target(op.b, b, at);
                        self.asm.test(c, c);
                        self.asm.cmov(Cond::Ne, t, rm);
                        t
                    }
                }
            }
            Code::Widen => {
                let high = op.dst + 1;
                if self.next_use(op.dst, at).is_some() {
                    let a = self.value(op.a, at);
                    let t = self.target(op.a, a, at);
                    self.define_in(op.dst, reads, at, t);
                } else {
                    self.release(reads, at);
                    self.unbind(op.dst);
                    self.words[usize::from(op.dst)].home = Home::Frame;
                }
                self.unbind(high);
                self.words[usize::from(high)].home = Home::Frame;
                if self.next_use(high, at).is_some() {
                    self.asm.store_imm(Self::frame(high), 0);
                }
                return Ok(());
            }
            _ => return Err(Refused::Malformed),
        };
        self.define_in(op.dst, reads, at, t);
        Ok(())
    }

    /// The half `high` of the operand `place` of the operation at `at`: the
    /// high half of an operand of one word is zero.
    fn half(&mut self, place: Place, high: bool, at: u32) -> Val {
        if high && !place.wide {
            return Val::Imm(0);
        }
        self.value(place.slot + Slot::from(high), at)
    }

    /// `<alu> dst, value`, through RDX where it must. `dst` is not RDX.
    fn alu_on(&mut self, alu: Alu, dst: Reg, value: Val) {
        match value {
            Val::Imm(value) if i32::try_from(value as i64).is_ok() => {
                self.asm.alu_imm(alu, Rm::Reg(dst), value as i32);
            }
            other => {
                let rm = self.rm(other, RDX);
                self.asm.alu(alu, dst, rm);
            }
        }
    }

    /// `reg &= mask`, in its shortest form, through RDX where it must.
    fn mask_on(&mut self, reg: Reg, mask: u64) {
        if mask == u64::MAX {
        } else if mask == 0 {
            self.asm.xor32(reg, reg);
        } else if mask == u64::from(u32::MAX) {
            self.asm.mov32(reg, reg);
        } else if i32::try_from(mask as i64).is_ok() {
            self.asm.alu_imm(Alu::And, Rm::Reg(reg), mask as i32);
        } else {
            self.asm.mov_imm(RDX, mask);
            self.asm.alu(Alu::And, reg, Rm::Reg(RDX));
        }
    }

    /// The result of a generic operation, its low word in RAX and its high
    /// one in RCX, into the words of `dst`.
    fn define_two(&mut self, dst: Place, reads: &[Slot], at: u32) {
        self.release(reads, at);
        let halves = [Some((dst.slot, RAX)), dst.wide.then(|| (dst.slot + 1, RCX))];
        for (word, source) in halves.into_iter().flatten() {
            self.unbind(word);
            self.words[usize::from(word)].home = Home::Frame;
            if self.next_use(word, at).is_none() {
                // The frame is its home, and nothing reads it there.
                continue;
            }
            let reg = self.allocate(at);
            self.asm.mov(reg, Rm::Reg(source));
            self.bind(word, reg, true);
        }
    }

    /// A generic operation (the values of two words, DESIGN.md H3), inline
    /// where the emitter has a form for its kind. `false`: it has none, and
    /// nothing was emitted.
    fn generic(&mut self, index: usize, op: &Op, reads: &[Slot]) -> bool {
        let at = index as u32;
        let Some(generic) = self.shape.generics.get(op.imm as usize).copied() else {
            return false;
        };
        let [a, b, c] = generic.args();
        let dst = generic.dst();
        let ty = generic.ty();
        let is_big =
            |value: Val| matches!(value, Val::Imm(value) if i32::try_from(value as i64).is_err());
        if !inlines(&generic) {
            return false;
        }
        if self.next_use(dst.slot, at).is_none()
            && (!dst.wide || self.next_use(dst.slot + 1, at).is_none())
        {
            // Nothing reads the result.
            self.release(reads, at);
            for word in [dst.slot, dst.slot + 1]
                .into_iter()
                .take(1 + usize::from(dst.wide))
            {
                self.unbind(word);
                self.words[usize::from(word)].home = Home::Frame;
            }
            return true;
        }
        let type_mask = match ty {
            ScalarType::Bits(width) if width < 128 => (1u128 << width) - 1,
            _ => u128::MAX,
        };
        let mask = match generic.kind() {
            GenericKind::Binary(_) => type_mask,
            GenericKind::Select => u128::MAX,
            GenericKind::Unary(Unary::Truncate(width)) if width < 128 => {
                generic.mask() & ((1u128 << width) - 1)
            }
            _ => generic.mask(),
        };
        match generic.kind() {
            GenericKind::Binary(operation @ (Binary::And | Binary::Or | Binary::Xor)) => {
                let alu = match operation {
                    Binary::And => Alu::And,
                    Binary::Or => Alu::Or,
                    _ => Alu::Xor,
                };
                let (al, ah) = (self.half(a, false, at), self.half(a, true, at));
                let (bl, bh) = (self.half(b, false, at), self.half(b, true, at));
                self.load(RAX, al);
                self.alu_on(alu, RAX, bl);
                if dst.wide {
                    self.load(RCX, ah);
                    self.alu_on(alu, RCX, bh);
                }
            }
            GenericKind::Binary(operation @ (Binary::Add | Binary::Sub)) => {
                let (al, ah) = (self.half(a, false, at), self.half(a, true, at));
                let (bl, bh) = (self.half(b, false, at), self.half(b, true, at));
                // The carry goes from the low word to the high one: nothing
                // between them may write the flags or need RDX.
                if is_big(bl) || is_big(bh) {
                    self.pinned = 0;
                    return false;
                }
                let (low, high) = if operation == Binary::Add {
                    (Alu::Add, Alu::Adc)
                } else {
                    (Alu::Sub, Alu::Sbb)
                };
                self.load(RAX, al);
                if dst.wide {
                    self.load(RCX, ah);
                }
                self.alu_on(low, RAX, bl);
                if dst.wide {
                    self.alu_on(high, RCX, bh);
                }
            }
            GenericKind::Binary(Binary::Mul) => {
                // The low 128 bits of the product (card 1528): `mul` gives
                // the whole product of the low words in RDX:RAX, and the
                // two cross products of a low and a high word add to its
                // high word. RCX takes them first, RAX holds one of them
                // until it is added, and RDX carries an immediate operand.
                let (al, ah) = (self.half(a, false, at), self.half(a, true, at));
                let (bl, bh) = (self.half(b, false, at), self.half(b, true, at));
                self.load(RCX, al);
                let rm = self.rm(bh, RDX);
                self.asm.imul(RCX, rm);
                self.load(RAX, ah);
                let rm = self.rm(bl, RDX);
                self.asm.imul(RAX, rm);
                self.asm.alu(Alu::Add, RCX, Rm::Reg(RAX));
                self.load(RAX, al);
                let rm = self.rm(bl, RDX);
                self.asm.mul(rm);
                self.asm.alu(Alu::Add, RCX, Rm::Reg(RDX));
            }
            GenericKind::Binary(operation) => {
                // Equal and NotEqual: the two halves of `a ^ b` are zero.
                let (al, ah) = (self.half(a, false, at), self.half(a, true, at));
                let (bl, bh) = (self.half(b, false, at), self.half(b, true, at));
                self.load(RAX, al);
                self.alu_on(Alu::Xor, RAX, bl);
                if a.wide || b.wide {
                    self.load(RCX, ah);
                    self.alu_on(Alu::Xor, RCX, bh);
                    self.asm.alu(Alu::Or, RAX, Rm::Reg(RCX));
                }
                self.asm.mov(RCX, Rm::Reg(RAX));
                self.asm.xor32(RAX, RAX);
                self.asm.test(RCX, RCX);
                self.asm.setcc_al(if operation == Binary::Equal {
                    Cond::E
                } else {
                    Cond::Ne
                });
                self.asm.xor32(RCX, RCX);
            }
            GenericKind::Unary(operation) => {
                let (al, ah) = (self.half(a, false, at), self.half(a, true, at));
                self.load(RAX, al);
                self.load(RCX, ah);
                if operation == Unary::BitNot {
                    self.asm.not(RAX);
                    self.asm.not(RCX);
                }
            }
            GenericKind::Slice { offset } => {
                let (al, ah) = (self.half(a, false, at), self.half(a, true, at));
                match offset {
                    128.. => {
                        self.asm.xor32(RAX, RAX);
                        self.asm.xor32(RCX, RCX);
                    }
                    64.. => {
                        self.load(RAX, ah);
                        self.asm.shift_imm(Shift::Shr, RAX, (offset - 64) as u8);
                        self.asm.xor32(RCX, RCX);
                    }
                    0 => {
                        self.load(RAX, al);
                        self.load(RCX, ah);
                    }
                    _ => {
                        let offset = offset as u8;
                        self.load(RAX, al);
                        self.asm.shift_imm(Shift::Shr, RAX, offset);
                        self.load(RCX, ah);
                        self.asm.mov(RDX, Rm::Reg(RCX));
                        self.asm.shift_imm(Shift::Shl, RDX, 64 - offset);
                        self.asm.alu(Alu::Or, RAX, Rm::Reg(RDX));
                        self.asm.shift_imm(Shift::Shr, RCX, offset);
                    }
                }
            }
            GenericKind::Concat { low_width } => {
                let (al, ah) = (self.half(a, false, at), self.half(a, true, at));
                let (bl, bh) = (self.half(b, false, at), self.half(b, true, at));
                match low_width {
                    128.. => {
                        self.asm.xor32(RAX, RAX);
                        self.asm.xor32(RCX, RCX);
                    }
                    64.. => {
                        self.load(RCX, al);
                        self.asm.shift_imm(Shift::Shl, RCX, (low_width - 64) as u8);
                        self.asm.xor32(RAX, RAX);
                    }
                    0 => {
                        self.load(RAX, al);
                        self.load(RCX, ah);
                    }
                    _ => {
                        let width = low_width as u8;
                        self.load(RAX, al);
                        self.load(RCX, ah);
                        self.asm.shift_imm(Shift::Shl, RCX, width);
                        self.asm.mov(RDX, Rm::Reg(RAX));
                        self.asm.shift_imm(Shift::Shr, RDX, 64 - width);
                        self.asm.alu(Alu::Or, RCX, Rm::Reg(RDX));
                        self.asm.shift_imm(Shift::Shl, RAX, width);
                    }
                }
                self.alu_on(Alu::Or, RAX, bl);
                self.alu_on(Alu::Or, RCX, bh);
            }
            GenericKind::Select => {
                // `b` where the word of `a` is not zero, else `c`. Every
                // move comes before its test: a move of zero is an `xor`.
                let condition = self.value(a.slot, at);
                let (bl, bh) = (self.half(b, false, at), self.half(b, true, at));
                let (cl, ch) = (self.half(c, false, at), self.half(c, true, at));
                for (target, taken, other) in [(RAX, bl, cl), (RCX, bh, ch)] {
                    if target == RCX && !dst.wide {
                        break;
                    }
                    match condition {
                        Val::Imm(value) => {
                            self.load(target, if value != 0 { taken } else { other })
                        }
                        Val::Reg(reg) => {
                            let rm = self.rm(taken, RDX);
                            self.load(target, other);
                            self.asm.test(reg, reg);
                            self.asm.cmov(Cond::Ne, target, rm);
                        }
                        Val::Mem(memory) => {
                            let rm = self.rm(taken, RDX);
                            self.load(target, other);
                            self.asm.alu_imm(Alu::Cmp, memory, 0);
                            self.asm.cmov(Cond::Ne, target, rm);
                        }
                    }
                }
            }
        }
        self.mask_on(RAX, mask as u64);
        if dst.wide {
            self.mask_on(RCX, (mask >> 64) as u64);
        }
        self.define_two(dst, reads, at);
        true
    }

    /// The value of `word` as it is now, without a new register.
    fn current(&self, word: Slot) -> Val {
        let w = self.words[usize::from(word)];
        match (w.reg, w.home) {
            (_, Home::Const(value)) => Val::Imm(value),
            (Some(reg), _) => Val::Reg(reg),
            (None, _) => Val::Mem(self.memory(word)),
        }
    }

    /// The end of the block: the outputs to the state, the PC, then the
    /// exit. The exits that chain go into `sites`: the label of each jump
    /// and of its stub. `slots` and `spans` are the words of each operation.
    fn outputs(&mut self, slots: &[Slot], spans: &[Span]) {
        let next = self.shape.next;
        let room = SITES - self.sites.len();
        let chain = self.shape.chain.filter(|chain| {
            (chain.sites || chain.jumps)
                && next.is_some_and(|next| !matches!(next.kind, NextPc::Fixed(_)))
        });
        // H5: a constant distance to a target in the page of the block is a
        // jump that its owner links. `closed`: the block reaches no other
        // target, and needs no look at the jump cache (card #3133).
        let mut jumps = [None; 2];
        let mut closed = false;
        let mut constant = None;
        match next.map(|next| next.kind) {
            Some(NextPc::Fixed(distance)) => constant = i32::try_from(distance as i64).ok(),
            Some(NextPc::Relative(place)) => {
                let (distances, all) = self.candidates(place.slot, slots, spans);
                if let (true, [Some(distance), None]) = (all, distances) {
                    constant = i32::try_from(distance as i64).ok();
                }
                if let Some(chain) = chain.filter(|chain| chain.sites) {
                    let linked = distances.into_iter().flatten().filter_map(|distance| {
                        let target = i64::from(chain.page_offset) + distance as i64;
                        let distance = i32::try_from(distance as i64).ok()?;
                        (0..4096).contains(&target).then_some(distance)
                    });
                    for (jump, distance) in jumps.iter_mut().zip(linked.take(room)) {
                        *jump = Some(distance);
                    }
                    let count = |list: usize| list == distances.iter().flatten().count();
                    closed = all && count(jumps.iter().flatten().count());
                }
            }
            _ => {}
        }
        // The word of the next PC goes into RCX before an output can write
        // over the slot that it is still in.
        if let Some(Next {
            kind: NextPc::Relative(place) | NextPc::Absolute(place),
            ..
        }) = next
            && constant.is_none()
        {
            let value = self.current(place.slot);
            self.load(RCX, value);
        }
        self.write_outputs();
        self.part(Part::WriteBack);
        let Some(next) = next else {
            self.asm.xor32(RAX, RAX);
            self.leave();
            return;
        };
        let pc = i32::try_from(u64::from(next.pc) * 16).unwrap_or(i32::MAX);
        let slot = Rm::Mem(R15, pc);
        // The new PC goes to its slot, and into RAX for the jump cache.
        let looks = chain.is_some_and(|chain| chain.jumps) && !closed;
        match (next.kind, constant) {
            (NextPc::Fixed(_) | NextPc::Relative(_), Some(distance)) if !looks => {
                self.asm.alu_imm(Alu::Add, slot, distance);
            }
            (NextPc::Relative(_), None) if !looks => self.asm.alu_store(Alu::Add, slot, RCX),
            (NextPc::Absolute(_), _) => {
                self.asm.store(slot, RCX);
                if looks {
                    self.asm.mov(RAX, Rm::Reg(RCX));
                }
            }
            (kind, constant) => {
                self.asm.mov(RAX, slot);
                match (kind, constant) {
                    (_, Some(distance)) => {
                        self.asm.alu_imm(Alu::Add, Rm::Reg(RAX), distance);
                    }
                    (NextPc::Fixed(distance), None) => {
                        self.asm.mov_imm(RDX, distance);
                        self.asm.alu(Alu::Add, RAX, Rm::Reg(RDX));
                    }
                    _ => self.asm.alu(Alu::Add, RAX, Rm::Reg(RCX)),
                }
                self.asm.store(slot, RAX);
            }
        }
        if !self.narrow(next.pc) {
            self.asm.store_imm(Rm::Mem(R15, pc + 8), 0);
        }
        if let (NextPc::Fixed(_), Some(chain)) = (next.kind, self.shape.chain)
            && chain.terminal
        {
            // Card T3-D2: the owner runs the instruction at the PC without
            // a return to its loop where it can. Every output is written,
            // and no host register but those of the context holds
            // anything, so the call keeps none. 0 and the exit codes leave
            // as they are, and anything else is the code of the next block.
            self.call_thunk(TERMINAL, &[]);
            self.asm.alu_imm(Alu::Cmp, Rm::Reg(RAX), LOWEST_CODE as i32);
            self.leave_if(Cond::B);
            self.asm.jmp_reg(RAX);
            return;
        }
        let Some(chain) = chain else {
            self.asm.xor32(RAX, RAX);
            self.leave();
            return;
        };
        // RCX holds the distance where more than one target is left. The last
        // jump of a block that reaches no other target needs no comparison.
        let last = jumps.iter().flatten().count().wrapping_sub(1);
        for (at, distance) in jumps.into_iter().flatten().enumerate() {
            let other = self.asm.label();
            let jump = self.asm.label();
            let stub = self.asm.label();
            if !(closed && at == last) {
                self.asm.alu_imm(Alu::Cmp, Rm::Reg(RCX), distance);
                self.asm.jcc(Cond::Ne, other);
            }
            self.count(CONTEXT_CHAINED);
            self.linkable_jump(jump, stub);
            self.asm.bind(other);
            self.asm.cold(true);
            self.asm.bind(stub);
            self.asm.mov_imm(RAX, CHAIN + self.sites.len() as u64);
            self.leave();
            self.asm.cold(false);
            self.sites.push((jump, stub));
        }
        if closed {
            return;
        }
        if !chain.jumps {
            self.asm.xor32(RAX, RAX);
            self.leave();
            return;
        }
        self.part(Part::NextPc);
        self.look_up(chain, chain.key);
        self.part(Part::JumpCache);
    }

    /// H6: go on through the jump cache, by the PC in RAX and the key `key`:
    /// one piece of code for all blocks (`lookup`, card #3133).
    fn look_up(&mut self, chain: Chain, key: u64) {
        let Ok(key) = u32::try_from(key) else {
            self.refused = Some(Refused::Malformed);
            return;
        };
        self.asm.mov_imm(RSI, key.into());
        if chain.verify {
            let (exit, miss) = (self.asm.label(), self.asm.label());
            probe(&mut self.asm, miss);
            self.count(CONTEXT_HITS);
            self.asm.mov_imm(RAX, VERIFY);
            self.asm.jmp(exit);
            self.asm.bind(miss);
            self.asm.mov_imm(RAX, LOOKUP);
            self.asm.bind(exit);
            self.leave();
        } else {
            let lookup = self.common.lookups[lookup_index(chain.serve, self.counting)];
            self.asm.jmp_absolute(lookup);
        }
    }

    /// The constant values that the word `slot` can have at the end of
    /// the block: a constant, or a `Select` of two constants (a
    /// conditional branch), and whether it has no other. `slots` and `spans`
    /// are the words that each operation reads and writes.
    fn candidates(&self, slot: Slot, slots: &[Slot], spans: &[Span]) -> ([Option<u64>; 2], bool) {
        let constant = |word: Slot| match self.initial.get(usize::from(word)) {
            Some(Home::Const(value)) => Some(*value),
            _ => None,
        };
        if let Some(value) = constant(slot) {
            return ([Some(value), None], true);
        }
        let Some((op, _)) = self
            .shape
            .ops
            .iter()
            .zip(spans)
            .rev()
            .find(|(_, span)| span.writes(slots).contains(&slot))
        else {
            return ([None, None], false);
        };
        if op.code != Code::Select || op.dst != slot {
            return ([None, None], false);
        }
        let (a, b) = (constant(op.a), constant(op.b));
        let all = a.is_some() && b.is_some();
        ([a, b.filter(|_| a != b)], all)
    }

    /// The outputs of the end of the block to the state.
    fn write_outputs(&mut self) {
        self.write_state(self.shape.outputs);
    }

    /// Whether the register slot `register` holds one word (`Shape::narrow`).
    fn narrow(&self, register: u32) -> bool {
        register < 128 && self.shape.narrow >> register & 1 == 1
    }

    /// Write `outputs` to the state, each word from where it is now: a
    /// register, a constant, the frame or the slot of an input. The code
    /// changes no register but RAX and RDX, and the places of the words do
    /// not change, so a stub can write them too (a side exit, card #1213).
    /// An input that is still in a slot that an output writes, other than
    /// its own, goes to the frame first. A narrow slot gets no store to its
    /// high half.
    fn write_state(&mut self, outputs: &[(u32, Place)]) {
        let targets = || {
            outputs.iter().map(|(register, _)| {
                let start = *register as i32 * 16;
                (start, start + 16)
            })
        };
        let words = &self.words;
        let moved = |register: u32, half: i32, word: Slot| {
            let w = words[usize::from(word)];
            matches!((w.reg, w.home), (None, Home::Slot(offset))
                if offset != register as i32 * 16 + half
                    && targets().any(|(start, end)| (start..end).contains(&offset)))
        };
        // Each half of an output: its slot, its offset in the slot, its
        // word, and whether that word goes through the frame.
        let halves = || {
            outputs.iter().flat_map(move |(register, place)| {
                let high = place.wide.then(|| (*register, 8, place.slot + 1));
                [Some((*register, 0, place.slot)), high]
                    .into_iter()
                    .flatten()
                    .map(move |(register, half, word)| {
                        (register, half, word, moved(register, half, word))
                    })
            })
        };
        for (_, _, word, moved) in halves() {
            if moved {
                let w = self.words[usize::from(word)];
                Self::home_code(&mut self.asm, word, w);
            }
        }
        for (register, place) in outputs {
            let base = *register as i32 * 16;
            if !place.wide && !self.narrow(*register) {
                self.asm.store_imm(Rm::Mem(R15, base + 8), 0);
            }
        }
        for (register, half, word, moved) in halves() {
            let target = Rm::Mem(R15, register as i32 * 16 + half);
            let w = self.words[usize::from(word)];
            let value = if moved {
                Val::Mem(Self::frame(word))
            } else if w.reg.is_none() && w.home == Home::Slot(register as i32 * 16 + half) {
                continue;
            } else {
                self.current(word)
            };
            match value {
                Val::Reg(reg) => self.asm.store(target, reg),
                Val::Imm(value) if i32::try_from(value as i64).is_ok() => {
                    self.asm.store_imm(target, value as i32);
                }
                Val::Imm(value) => {
                    self.asm.mov_imm(RAX, value);
                    self.asm.store(target, RAX);
                }
                Val::Mem(memory) => {
                    self.asm.mov(RAX, memory);
                    self.asm.store(target, RAX);
                }
            }
        }
    }
}

/// The size of a load or a store that the block makes inline, and whether
/// it is a store.
fn inline_access(op: &Op, memory: Memory) -> Option<(u8, bool)> {
    if memory == Memory::Thunk || op.aux & THUNK_ACCESS != 0 {
        return None;
    }
    let (bytes, store) = match op.code {
        Code::Load1 => (1, false),
        Code::Load2 => (2, false),
        Code::Load4 => (4, false),
        Code::Load8 => (8, false),
        Code::Store1 => (1, true),
        Code::Store2 => (2, true),
        Code::Store4 => (4, true),
        Code::Store8 => (8, true),
        Code::LoadPair => (16, false),
        Code::StorePair => (16, true),
        Code::Zero => (ZERO_BYTES, true),
        _ => return None,
    };
    Some((bytes, store))
}

/// The words of the frame of `shape` that its code writes: the results of
/// its operations and its inputs. Every other word is a constant, which no
/// run changes. K3 fills the written words with a pattern before a replay,
/// so that a word that the code reads before it writes it shows.
pub fn written(shape: &Shape) -> Result<Vec<bool>, Refused> {
    let mut scratch = Scratch::default();
    analyse(shape, &mut scratch)?;
    Ok(scratch.written)
}

/// The words that one operation reads and then those that it writes, as a
/// range of `Scratch::slots`.
#[derive(Clone, Copy, Debug)]
struct Span {
    start: u32,
    writes: u32,
    end: u32,
}

impl Span {
    fn reads<'s>(&self, slots: &'s [Slot]) -> &'s [Slot] {
        &slots[self.start as usize..self.writes as usize]
    }

    fn writes<'s>(&self, slots: &'s [Slot]) -> &'s [Slot] {
        &slots[self.writes as usize..self.end as usize]
    }
}

/// The buffers of the emitter, which the JIT keeps from one block to the
/// next (3e DESIGN.md J11): once they have grown to the size of the blocks
/// that it compiles, a block makes no heap call in the emitter.
#[derive(Default)]
pub struct Scratch {
    /// The code of the last block, and the labels of its jumps that chain
    /// and of their stubs, in the order of their exit indices.
    pub(crate) asm: Asm,
    pub(crate) sites: Vec<(Label, Label)>,
    /// The finished code of the last block.
    pub(crate) code: Vec<u8>,
    /// The positions at which each word is read, in order. Only the first
    /// entries, one for each word of the block, are of the block.
    uses: Vec<Vec<u32>>,
    /// The words that each operation reads and writes.
    slots: Vec<Slot>,
    spans: Vec<Span>,
    /// The words that something writes, and where each word is at the head
    /// of the block.
    written: Vec<bool>,
    homes: Vec<Home>,
    words: Vec<Word>,
    cursor: Vec<usize>,
    /// For each operation, the comparison that it reads as flags, and
    /// whether the emitter skips it (H8a).
    fused: Vec<Option<Fusion>>,
    skip: Vec<bool>,
    /// For each inline access, the operands of the addition that it takes
    /// into its address (card #1213).
    folded: Vec<Option<(Slot, Slot)>>,
    all: Vec<Slot>,
    /// The bytes of the hot code of the last block by `HOT_PARTS`.
    pub(crate) hot: [u32; HOT_PARTS.len()],
}

/// What `emit` knows of a block before its pass, into the buffers of
/// `scratch`: the uses of every word, the words of every operation, the
/// words that something writes, and the home of every word.
fn analyse(shape: &Shape, scratch: &mut Scratch) -> Result<(), Refused> {
    let words = shape.frame.len();
    if words > i32::MAX as usize / 8 {
        return Err(Refused::Size);
    }
    let in_frame = |slot: Slot| usize::from(slot) < words;
    let end = u32::try_from(shape.ops.len()).map_err(|_| Refused::Size)?;
    // The uses of every word, and the words that something writes.
    if scratch.uses.len() < words {
        scratch.uses.resize_with(words, Vec::new);
    }
    let uses = &mut scratch.uses[..words];
    for list in uses.iter_mut() {
        list.clear();
    }
    let written = &mut scratch.written;
    written.clear();
    written.resize(words, false);
    let slots = &mut scratch.slots;
    slots.clear();
    scratch.spans.clear();
    for (index, op) in shape.ops.iter().enumerate() {
        let start = slots.len();
        let writes = uses_of(op, shape.generics, shape, slots).ok_or(Refused::Malformed)?;
        let span = Span {
            start: start as u32,
            writes: writes as u32,
            end: slots.len() as u32,
        };
        if !slots[start..].iter().all(|slot| in_frame(*slot)) {
            return Err(Refused::Malformed);
        }
        for slot in span.reads(slots) {
            let list = &mut uses[usize::from(*slot)];
            if list.last() != Some(&(index as u32)) {
                list.push(index as u32);
            }
        }
        for slot in span.writes(slots) {
            written[usize::from(*slot)] = true;
        }
        scratch.spans.push(span);
    }
    let homes = &mut scratch.homes;
    homes.clear();
    homes.resize(words, Home::Frame);
    for (place, register) in shape.inputs {
        let offset = i32::try_from(*register as usize * 16).map_err(|_| Refused::Size)?;
        let parts = [
            Some((place.slot, offset)),
            place.wide.then(|| (place.slot + 1, offset + 8)),
        ];
        for (slot, offset) in parts.into_iter().flatten() {
            if !in_frame(slot) {
                return Err(Refused::Malformed);
            }
            written[usize::from(slot)] = true;
            homes[usize::from(slot)] = Home::Slot(offset);
        }
    }
    for (register, place) in shape.outputs {
        if *register as usize * 16 + 16 > i32::MAX as usize {
            return Err(Refused::Size);
        }
        let slots = [Some(place.slot), place.wide.then(|| place.slot + 1)];
        for slot in slots.into_iter().flatten() {
            if !in_frame(slot) {
                return Err(Refused::Malformed);
            }
            uses[usize::from(slot)].push(end);
        }
    }
    if let Some(next) = shape.next {
        if next.pc as usize * 16 + 16 > i32::MAX as usize {
            return Err(Refused::Size);
        }
        if let NextPc::Relative(place) | NextPc::Absolute(place) = next.kind {
            if place.wide || !in_frame(place.slot) {
                return Err(Refused::Malformed);
            }
            uses[usize::from(place.slot)].push(end);
        }
    }
    for (slot, home) in homes.iter_mut().enumerate() {
        if !written[slot] {
            *home = Home::Const(shape.frame[slot]);
        }
    }
    Ok(())
}

/// Emit the code of `shape` into `scratch.asm`, with the labels of the
/// jumps that chain and of their stubs in `scratch.sites`, in the order of
/// their exit indices. `common`: the code that all blocks share. `host_flags` turns on the forms of H8. The count of
/// comparisons that became host flags, and the count of lazy conditions
/// that are inline. `counting`: the code counts (`Jit::counting`).
#[allow(clippy::too_many_arguments)]
pub fn emit(
    shape: &Shape,
    common: Common,
    features: Features,
    defect: Defect,
    host_flags: bool,
    align_jumps: bool,
    counting: bool,
    scratch: &mut Scratch,
) -> Result<(u64, u64), Refused> {
    analyse(shape, scratch)?;
    let words = shape.frame.len();
    let count = shape.ops.len();
    scratch.fused.clear();
    scratch.fused.resize(count, None);
    scratch.skip.clear();
    scratch.skip.resize(count, false);
    if host_flags {
        fusions(
            shape.ops,
            shape.leaves,
            &scratch.homes,
            &mut scratch.uses[..words],
            &mut scratch.fused,
            &mut scratch.skip,
        );
    }
    scratch.folded.clear();
    scratch.folded.resize(count, None);
    folds(
        shape,
        &scratch.slots,
        &scratch.spans,
        &mut scratch.uses[..words],
        &mut scratch.folded,
        &mut scratch.skip,
    );
    let mut asm = std::mem::take(&mut scratch.asm);
    asm.clear();
    scratch.sites.clear();
    let initial = std::mem::take(&mut scratch.homes);
    let mut states = std::mem::take(&mut scratch.words);
    states.clear();
    states.extend(initial.iter().map(|&home| Word {
        home,
        reg: None,
        dirty: false,
    }));
    let mut cursor = std::mem::take(&mut scratch.cursor);
    cursor.clear();
    cursor.resize(words, 0);
    let leave = shape.chain.map(|_| asm.label());
    let mut emitter = Emitter {
        asm,
        initial,
        words: states,
        owner: [None; 16],
        uses: std::mem::take(&mut scratch.uses),
        cursor,
        pinned: 0,
        common,
        refused: None,
        leave,
        features,
        defect,
        align_jumps,
        counting,
        shape,
        lazy: 0,
        all: std::mem::take(&mut scratch.all),
        sites: std::mem::take(&mut scratch.sites),
        hot: Default::default(),
    };
    let result = emitter.body(
        host_flags,
        &scratch.slots,
        &scratch.spans,
        &scratch.fused,
        &scratch.folded,
        &scratch.skip,
    );
    let fused = scratch
        .fused
        .iter()
        .filter(|fusion| fusion.is_some())
        .count() as u64;
    let lazy = emitter.lazy;
    scratch.asm = emitter.asm;
    scratch.homes = emitter.initial;
    scratch.words = emitter.words;
    scratch.uses = emitter.uses;
    scratch.cursor = emitter.cursor;
    scratch.all = emitter.all;
    scratch.sites = emitter.sites;
    scratch.hot = emitter.hot;
    result.map(|()| (fused, lazy))
}

impl Emitter<'_> {
    /// The pass over the operations of the block, after its analysis, and
    /// its end.
    fn body(
        &mut self,
        host_flags: bool,
        slots: &[Slot],
        spans: &[Span],
        fused: &[Option<Fusion>],
        folded: &[Option<(Slot, Slot)>],
        skip: &[bool],
    ) -> Result<(), Refused> {
        let shape = self.shape;
        // H5: the head of a block that chains loads its own frame, when it
        // has one, because a jump from another block reaches it. It names
        // itself where it leaves (`leave`) and to what it calls.
        if let Some(chain) = shape.chain
            && shape.shared.is_none()
        {
            self.asm.mov_imm(R14, chain.frame);
        }
        // H10: the head of the block takes its instructions from the budget,
        // and leaves when the budget is spent.
        let spent = self.asm.label();
        let count = i32::try_from(shape.instructions).map_err(|_| Refused::Size)?;
        self.asm
            .alu_imm(Alu::Sub, Rm::Mem(R13, CONTEXT_BUDGET), count);
        self.asm.jcc(Cond::S, spent);
        self.asm.cold(true);
        self.asm.bind(spent);
        self.asm
            .alu_imm(Alu::Add, Rm::Mem(R13, CONTEXT_BUDGET), count);
        self.asm.mov_imm(RAX, BUDGET);
        self.leave();
        self.asm.cold(false);
        // H7: the block counts its inlined loads and stores, for the hit rate.
        let inlined = shape
            .ops
            .iter()
            .filter(|op| {
                inline_access(op, shape.memory).is_some() || self.inline_atomic(op).is_some()
            })
            .count();
        if inlined != 0 && self.counting {
            let inlined = i32::try_from(inlined).map_err(|_| Refused::Size)?;
            self.asm
                .alu_imm(Alu::Add, Rm::Mem(R13, CONTEXT_ACCESSES), inlined);
        }
        self.part(Part::Head);
        for (index, op) in shape.ops.iter().enumerate() {
            if skip[index] {
                continue;
            }
            let span = spans[index];
            let (reads, writes) = (span.reads(slots), span.writes(slots));
            let lazy = match op.code {
                Code::Call => shape
                    .calls
                    .get(op.imm as usize)
                    .and_then(|call| call.condition.as_ref())
                    .filter(|lazy| host_flags && self.lazy_fits(lazy, reads, writes)),
                _ => None,
            };
            if let Some((bytes, store)) = inline_access(op, shape.memory) {
                self.access(index, op, reads, bytes, store, folded[index]);
                self.part(if store { Part::Stores } else { Part::Loads });
            } else if let Some(atomic) = self.inline_atomic(op) {
                self.atomic(index, atomic, reads);
                self.part(Part::Stores);
            } else if let Some(lazy) = lazy {
                self.lazy_condition(index, lazy, reads);
                self.part(Part::Calls);
            } else if op.code == Code::Generic {
                if !self.generic(index, op, reads) {
                    self.effect(index, reads, writes);
                }
                self.part(Part::TwoWords);
            } else if op.code as u8 >= FIRST_EFFECT && op.code != Code::Guard {
                self.effect(index, reads, writes);
                self.part(Part::Calls);
            } else if op.code == Code::Guard {
                self.guard(index, op, reads, fused[index]);
                self.part(Part::Calls);
            } else if let (Code::Select, Some(fusion)) = (op.code, fused[index]) {
                self.fused_select(index, op, reads, fusion);
            } else {
                self.pure(index, op, reads)?;
            }
            self.part(Part::OneWord);
        }
        self.outputs(slots, spans);
        if let Some(refused) = self.refused {
            return Err(refused);
        }
        self.part(Part::NextPc);
        self.name_and_leave();
        self.asm.align_cold();
        Ok(())
    }
}
