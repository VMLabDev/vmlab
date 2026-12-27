//! What a CPU keeps of a translated block (3e DESIGN.md J11, card #3125).
//!
//! A translation makes a `Body`: the block as the interpreter runs it and
//! as the emitter reads it, with every operation. The CPU has one, in the
//! buffers of its `Translator`, for the block that it lifted last. What
//! stays of a block is a `Compiled`, its record: one allocation with what
//! the loop, the thunk and the store of the blocks read. Only a block that
//! the interpreter runs again and again keeps its `Body` too
//! (`Compiled::kept`): every block while the JIT is off, one that the
//! emitter refused, and every block while K3 checks them.
//!
//! What reads a block after its compile, and where it finds it:
//!
//! | Reader | What it reads |
//! |---|---|
//! | a lookup of the loop, a link, a miss of the jump cache | the key, the epoch and the stamp, the code |
//! | the end of a run | the count of instructions, the last instruction |
//! | an operation in the thunk | that operation, its access, call or generic operation |
//! | an exit by a fault, or by a store into translated code | the cold operations and the outputs of the leave: lifted again |
//! | a compile after a drop of a part of the region | every operation: lifted again |
//! | a run that a kick or the budget stopped at the head | every operation: lifted again |
//! | K3 | every operation: kept |
//! | the statistics | the count of bytes |
//!
//! **A block lifted again is the same block.** The code in the memory of the
//! guest can have changed since the compile, and a block whose store wrote
//! over its own page leaves after that write. So nothing is read from there:
//! the record has the words of its instructions, in the order in which the
//! lifter read them, and everything else that the lifter reads
//! (`Compiled::source`: the context, the instruction sets, the flags, the
//! place in the page). A lift is a function of those, on every CPU. The record also has a digest of what an exit reads,
//! and the operations of the thunk. Both are compared after each lift
//! (`Compiled::differs`): a difference is a defect, and stops the CPU before
//! a wrong register is written, with a message that names what differs.
//!
//! Sources read: none. This file holds no instruction semantics.

use super::*;
use std::alloc::Layout;
use std::ptr::NonNull;

/// What a block was lifted from beside its words: a block of one
/// instruction, whether direct branches are joined (3e DESIGN.md J14), and
/// what the model of the CPU has (`Builder::set_bti`,
/// `Builder::set_inline_pac`).
pub(super) mod flag {
    pub const SINGLE: u8 = 1;
    pub const JOINS: u8 = 2;
    pub const BTI: u8 = 4;
    pub const INLINE_PAC: u8 = 8;
}

/// Which code a `Body` was lifted from, with its words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Source {
    pub phys: u64,
    pub context: Context,
    /// The instruction sets of the CPU that lifted it first. A CPU that
    /// lifts it again can be another one, or not know its own yet (stops
    /// G1791 and G2330 of macos-m1).
    pub features: crate::Features,
    pub flags: u8,
}

/// A block as the interpreter runs it and the emitter reads it: the
/// pre-decoded form.
#[derive(Default)]
pub(super) struct Body {
    /// `None`: the buffers hold no whole block.
    pub source: Option<Source>,
    /// The context that its end leaves in (`Builder::onward`), of a whole
    /// block.
    pub onward: Option<Context>,
    /// The words that the lifter read, in their order, with that of an
    /// instruction that it did not take and that ended the block.
    pub words: Vec<u32>,
    pub instructions: u32,
    /// The operations in the order in which they run: the pure ones, and
    /// between them the loads, the stores, the guards and the helper calls.
    pub ops: Vec<Op>,
    pub generics: Vec<Generic>,
    pub accesses: Vec<Access16>,
    pub leaves: Vec<Leave>,
    /// The operations, the inputs and the outputs of the leaves, each leave
    /// a range of them (`Leave::ops`).
    pub leave_ops: Vec<Op>,
    pub leave_inputs: Vec<(Place, u32)>,
    pub leave_outputs: Vec<(u32, Place)>,
    /// The side exits of a superblock (3e DESIGN.md J14), by their leave.
    pub sides: Vec<jit::Side>,
    /// The words of the scalars. The constants are in place.
    pub frame: Vec<u64>,
    /// The words of `frame` that hold a constant.
    pub constants: Vec<Slot>,
    /// The helper calls (R10).
    pub calls: Vec<Call>,
    /// Words of the frame, register slot: copied in before the block runs.
    pub inputs: Vec<(Place, u32)>,
    /// Register slot, words of the frame: copied out after it.
    pub outputs: Vec<(u32, Place)>,
    /// The last instruction, when the loop runs it: its distance in bytes
    /// from the first, and what it does.
    pub terminal: Option<(u64, Trap)>,
    /// The words of the next PC, and whether they hold its distance from
    /// the PC at the entry (`A64Next::Relative`). The loop sets the PC from
    /// them after the outputs.
    pub next: Option<(Place, bool)>,
}

impl Body {
    /// A copy with lists of their own size, for the interpreter.
    pub fn keep(&self) -> Box<Self> {
        Box::new(Self {
            source: self.source,
            onward: self.onward,
            words: Vec::new(),
            instructions: self.instructions,
            ops: self.ops.clone(),
            generics: self.generics.clone(),
            accesses: self.accesses.clone(),
            leaves: self.leaves.clone(),
            leave_ops: self.leave_ops.clone(),
            leave_inputs: self.leave_inputs.clone(),
            leave_outputs: self.leave_outputs.clone(),
            sides: Vec::new(),
            frame: self.frame.clone(),
            constants: Vec::new(),
            calls: self.calls.clone(),
            inputs: self.inputs.clone(),
            outputs: self.outputs.clone(),
            terminal: self.terminal,
            next: self.next,
        })
    }

    /// The bytes of the block, itself and on the heap.
    pub fn heap_bytes(&self) -> usize {
        fn of<T>(list: &Vec<T>) -> usize {
            list.capacity() * std::mem::size_of::<T>()
        }
        std::mem::size_of::<Self>()
            + of(&self.ops)
            + of(&self.generics)
            + of(&self.accesses)
            + of(&self.leaves)
            + of(&self.leave_ops)
            + of(&self.leave_inputs)
            + of(&self.leave_outputs)
            + of(&self.frame)
            + of(&self.calls)
            + of(&self.inputs)
            + of(&self.outputs)
    }

    /// A digest of what an exit reads of the block and of where the
    /// compiled code left it: the leaves, their operations, inputs and
    /// outputs with the words of the frame that they name, and the
    /// constants. Every translation makes one, so the operations that no
    /// exit reads are not in it: a record compares its own (`differs`).
    pub fn digest(&self) -> u32 {
        let mut hash = self.frame.len() as u64;
        let mut mix = |value: u64| {
            hash = (hash.rotate_left(5) ^ value).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        };
        let place = |place: &Place| u64::from(place.slot) << 1 | u64::from(place.wide);
        for op in &self.leave_ops {
            mix(u64::from(op.code as u8)
                | u64::from(op.aux) << 8
                | u64::from(op.dst) << 16
                | u64::from(op.a) << 32
                | u64::from(op.b) << 48);
            mix(op.imm);
        }
        for leave in &self.leaves {
            mix(leave.at ^ u64::from(leave.completed) << 32);
            mix(u64::from(leave.ops.end)
                | u64::from(leave.inputs.end) << 20
                | u64::from(leave.outputs.end) << 40);
        }
        for (from, register) in &self.leave_inputs {
            mix(place(from) << 32 | u64::from(*register));
        }
        // The longest list of a block, so two go in one step: a place has
        // 17 bits, and a register slot takes fewer than 15.
        let output = |(register, from): &(u32, Place)| place(from) << 15 | u64::from(*register);
        let (pairs, last) = self.leave_outputs.as_chunks::<2>();
        for [first, second] in pairs {
            mix(output(first) << 32 | output(second));
        }
        for last in last {
            mix(output(last));
        }
        for slot in &self.constants {
            mix(self.frame[usize::from(*slot)]);
        }
        (hash >> 32) as u32
    }
}

/// What the record of a block takes of its `Body`: the operations that
/// compiled code asks the thunk for, and the helper calls that it calls a
/// function of this file for, each under a number of its own. The buffers
/// of the CPU.
#[derive(Default)]
pub(super) struct Numbers {
    /// The number of each operation and of each call, `u32::MAX` for one
    /// that is not kept.
    pub ops: Vec<u32>,
    pub calls: Vec<u32>,
    kept_ops: Vec<Op>,
    kept_generics: Vec<Generic>,
    kept_calls: Vec<Call>,
}

/// The number of an operation or of a call that the record does not have:
/// compiled code never asks for one, and the thunk stops the CPU.
const NOT_KEPT: u32 = u32::MAX;

impl Numbers {
    /// Choose what the record of `lifted` keeps.
    pub fn of(&mut self, lifted: &Body) {
        self.ops.clear();
        self.calls.clear();
        self.kept_ops.clear();
        self.kept_generics.clear();
        self.kept_calls.clear();
        for call in &lifted.calls {
            // A call with its words in registers has no function of this
            // file, unless it is a condition, which can go to the thunk.
            let number = if call.condition || register_call(call).is_none() {
                self.kept_calls.push(*call);
                self.kept_calls.len() as u32 - 1
            } else {
                NOT_KEPT
            };
            self.calls.push(number);
        }
        for op in &lifted.ops {
            let imm = match op.code {
                Code::Guard => Some(packed_guard(op, &lifted.leaves)),
                Code::Call => {
                    let index = op.imm as usize;
                    lifted.calls[index]
                        .condition
                        .then(|| u64::from(self.calls[index]))
                }
                Code::Generic => {
                    let generic = lifted.generics[op.imm as usize];
                    (!jit::emit::inlines(&generic)).then(|| {
                        self.kept_generics.push(generic);
                        self.kept_generics.len() as u64 - 1
                    })
                }
                code => (code as u8 >= FIRST_EFFECT).then_some(op.imm),
            };
            let number = match imm {
                Some(imm) => {
                    self.kept_ops.push(Op { imm, ..*op });
                    self.kept_ops.len() as u32 - 1
                }
                None => NOT_KEPT,
            };
            self.ops.push(number);
        }
    }
}

/// The `imm` of a guard in a record: its leave in the low 32 bits, and for
/// a guard of an alignment what the thunk needs to tell whether the access
/// faults (`Body::guard`), so that it reads no leave.
fn packed_guard(op: &Op, leaves: &[Leave]) -> u64 {
    let leave = &leaves[op.imm as usize];
    match (leave.class, leave.address) {
        (
            ExceptionClass::Alignment {
                write,
                always,
                unprivileged,
                device,
            },
            Some(address),
        ) => {
            op.imm
                | u64::from(address) << 32
                | 1 << 48
                | u64::from(write) << 49
                | u64::from(always) << 50
                | u64::from(unprivileged) << 51
                | u64::from(device) << 52
        }
        _ => op.imm,
    }
}

/// The class and the word of the address that `packed_guard` put into
/// `imm`. A guard of any other class leaves the block whenever it fails.
pub(super) fn unpacked_guard(imm: u64) -> (ExceptionClass, Option<Slot>) {
    let bit = |n: u32| imm >> n & 1 == 1;
    if !bit(48) {
        return (ExceptionClass::Undefined, None);
    }
    (
        ExceptionClass::Alignment {
            write: bit(49),
            always: bit(50),
            unprivileged: bit(51),
            device: (imm >> 52) as u8,
        },
        Some((imm >> 32) as Slot),
    )
}

/// The record of a block: its head. The tables of `Tables` follow it in the
/// same allocation, which `BlockBox` owns.
#[repr(C, align(16))]
pub(super) struct Compiled {
    /// The physical address of the first instruction. No block holds its
    /// virtual address: it computes its addresses from the PC at its entry
    /// (`Builder::code_address`).
    pub phys: u64,
    pub context: Context,
    /// The context that its end leaves in (`Builder::onward`).
    pub onward: Context,
    /// What it was lifted from (`Source::features`, `flag`).
    pub features: crate::Features,
    pub flags: u8,
    /// Why the block was translated, for the count of the compiles by
    /// cause (3e DESIGN.md J11).
    pub origin: Origin,
    /// The emitter has no form for an operation of the block on this host:
    /// it runs in the interpreter (H2b).
    pub refused: bool,
    /// The epoch of the CPU in which the stamp was last seen to hold, and
    /// the stamp of the memory for the bytes of the code.
    pub epoch: u64,
    pub stamp: Option<CodeStamp>,
    /// The watch word of the page when the code was read
    /// (`Memory::watch_code`), and the class of the CPU that compiled the
    /// block: what a store that several CPUs share knows the block by
    /// (`shared`). `epoch`, `stamp`, `checks`, `code` and `kept` belong to a
    /// CPU with a cache of its own: a record that is shared never changes.
    pub watch: Option<u32>,
    pub class: u32,
    /// In such a store: the part of the region that the code of the block is
    /// in, and that the record goes with (macos-m1 card #3146). `epoch` is
    /// then the number of the block among those that went into parts used
    /// before, or 0 (`shared::Member::take`).
    pub part: u32,
    pub instructions: u32,
    /// The runs of the compiled code that K3 checked.
    pub checks: u32,
    /// The last instruction, when the loop runs it: its distance in bytes
    /// from the first, and what it does.
    pub terminal: Option<(u64, Trap)>,
    /// The compiled code of the block, when the JIT is on (3e DESIGN.md
    /// J1). Code of an older generation of the region is none.
    pub code: Option<jit::Entry>,
    /// The block with all of its operations, where the interpreter runs it
    /// again and again.
    pub kept: Option<Box<Body>>,
    /// The words that the block uses of the frame that its CPU runs it in
    /// (`Translator::run_frame`). The record does not name the frame, so
    /// that more than one CPU can run it.
    frame_words: u32,
    /// `Body::digest` of the block.
    digest: u32,
    tables: Tables,
    /// The allocation, for the tables: a reference to the head reaches the
    /// head alone.
    base: NonNull<u8>,
}

/// The lengths of the lists behind the head of a record, in their order.
/// Each list has items of no higher alignment than the list before it, so
/// there is no gap between them.
#[derive(Clone, Copy, Debug, Default)]
struct Tables {
    calls: u16,
    generics: u16,
    ops: u16,
    accesses: u16,
    words: u16,
}

const _: () = {
    assert!(align_of::<Call>() <= align_of::<Compiled>());
    assert!(align_of::<Generic>() <= align_of::<Call>());
    assert!(align_of::<Op>() <= align_of::<Generic>());
    assert!(align_of::<Access16>() <= align_of::<Op>());
    assert!(align_of::<u32>() <= align_of::<Access16>());
};

impl Tables {
    /// Where each list starts, and the end of the last.
    #[inline(always)]
    fn offsets(&self) -> [usize; 6] {
        let calls = size_of::<Compiled>();
        let generics = calls + usize::from(self.calls) * size_of::<Call>();
        let ops = generics + usize::from(self.generics) * size_of::<Generic>();
        let accesses = ops + usize::from(self.ops) * size_of::<Op>();
        let words = accesses + usize::from(self.accesses) * size_of::<Access16>();
        let end = words + usize::from(self.words) * size_of::<u32>();
        [calls, generics, ops, accesses, words, end]
    }

    fn layout(&self) -> Layout {
        let [.., end] = self.offsets();
        Layout::from_size_align(end, align_of::<Compiled>()).expect("a record of a few KiB")
    }
}

impl Compiled {
    /// The list of `count` items at `offset` of the allocation.
    ///
    /// # Safety
    /// `offset` and `count` are those of one of the tables.
    #[inline(always)]
    unsafe fn table<T: Copy>(&self, offset: usize, count: u16) -> &[T] {
        // SAFETY: `BlockBox::new` filled the table, nothing writes it after
        // that, and it lives as long as the head.
        unsafe {
            std::slice::from_raw_parts(self.base.as_ptr().add(offset).cast(), usize::from(count))
        }
    }

    /// The helper calls that compiled code calls a function of `exec` for,
    /// and those of `ops`.
    #[inline(always)]
    pub fn calls(&self) -> &[Call] {
        // SAFETY: the offset and the count of the list.
        unsafe { self.table(self.tables.offsets()[0], self.tables.calls) }
    }

    /// The generic operations of `ops`.
    #[inline(always)]
    pub fn generics(&self) -> &[Generic] {
        // SAFETY: as above.
        unsafe { self.table(self.tables.offsets()[1], self.tables.generics) }
    }

    /// The operations that compiled code asks the thunk for, by their
    /// number (`Numbers`).
    #[inline(always)]
    pub fn ops(&self) -> &[Op] {
        // SAFETY: as above.
        unsafe { self.table(self.tables.offsets()[2], self.tables.ops) }
    }

    /// The accesses of `ops`.
    #[inline(always)]
    pub fn accesses(&self) -> &[Access16] {
        // SAFETY: as above.
        unsafe { self.table(self.tables.offsets()[3], self.tables.accesses) }
    }

    /// The words that the block was lifted from (`Body::words`).
    pub fn words(&self) -> &[u32] {
        // SAFETY: as above.
        unsafe { self.table(self.tables.offsets()[4], self.tables.words) }
    }

    /// The words that the block uses of `frame`, that of the CPU which runs
    /// it.
    ///
    /// # Safety
    /// `frame` has `FRAME_WORDS` words, every one that a `Slot` names, and
    /// lives as long as the result. No other reference into it does, and
    /// the compiled code of its CPU does not run meanwhile.
    #[inline(always)]
    pub unsafe fn frame_words<'a>(&self, frame: *mut u64) -> &'a mut [u64] {
        // SAFETY: the caller's promise.
        unsafe { std::slice::from_raw_parts_mut(frame, self.frame_words as usize) }
    }

    /// The bytes that the block holds, for the bound of the store of its
    /// cache.
    pub fn heap_bytes(&self) -> usize {
        self.tables.layout().size() + self.kept.as_ref().map_or(0, |kept| kept.heap_bytes())
    }

    pub fn source(&self) -> Source {
        Source {
            phys: self.phys,
            context: self.context,
            features: self.features,
            flags: self.flags,
        }
    }

    /// What of `lifted`, which was made from the words of the record, and of
    /// `numbers`, what it kept, is not as in the block that the record was
    /// made of. `None`: it is the same block. The text goes to the log: it has
    /// names of fields and counts, and nothing of the code of the guest.
    pub fn differs(&self, lifted: &Body, numbers: &Numbers) -> Option<String> {
        let fields = |op: &Op| (op.code as u8, op.aux, op.dst, op.a, op.b, op.imm);
        let ops = || self.ops().iter().map(fields);
        let kept = || numbers.kept_ops.iter().map(fields);
        let counts = [
            ("words", self.words().len(), lifted.words.len()),
            (
                "instructions",
                self.instructions as usize,
                lifted.instructions as usize,
            ),
            ("frame words", self.frame_words as usize, lifted.frame.len()),
            ("calls", self.calls().len(), numbers.kept_calls.len()),
            (
                "generics",
                self.generics().len(),
                numbers.kept_generics.len(),
            ),
            ("accesses", self.accesses().len(), lifted.accesses.len()),
            ("operations", self.ops().len(), numbers.kept_ops.len()),
        ];
        let same = [
            ("exits", self.digest == lifted.digest()),
            ("last instruction", self.terminal == lifted.terminal),
            ("context at the end", Some(self.onward) == lifted.onward),
            ("operations", ops().eq(kept())),
        ];
        if counts.iter().all(|(_, was, is)| was == is) && same.iter().all(|(_, same)| *same) {
            return None;
        }
        let counted = counts
            .iter()
            .filter(|(_, was, is)| was != is)
            .map(|(name, was, is)| format!("{name} {was} then, {is} now"));
        let other = same
            .iter()
            .filter(|(_, same)| !same)
            .map(|(name, _)| format!("{name} not the same"));
        Some(counted.chain(other).collect::<Vec<_>>().join("; "))
    }
}

/// A record on the heap, which never moves: compiled code holds its
/// address.
pub(super) struct BlockBox(NonNull<Compiled>);

// SAFETY: the record owns its allocation, and holds no pointer to anything
// else.
unsafe impl Send for BlockBox {}
// SAFETY: a shared reference to a record only reads it.
unsafe impl Sync for BlockBox {}

impl BlockBox {
    /// The record of the block `lifted`, of `source`. With `compiled`, what
    /// its compiled code needs: the numbers of its operations. Without, it
    /// runs in the interpreter and keeps the whole block. `None`: a list is
    /// too long for the record.
    pub fn new(lifted: &Body, source: Source, compiled: Option<&Numbers>) -> Option<Self> {
        let none = Numbers::default();
        let numbers = compiled.unwrap_or(&none);
        let accesses: &[Access16] = if compiled.is_some() {
            &lifted.accesses
        } else {
            &[]
        };
        let count = |len: usize| u16::try_from(len).ok();
        let tables = Tables {
            calls: count(numbers.kept_calls.len())?,
            generics: count(numbers.kept_generics.len())?,
            ops: count(numbers.kept_ops.len())?,
            accesses: count(accesses.len())?,
            words: count(lifted.words.len())?,
        };
        let layout = tables.layout();
        // SAFETY: the layout holds the head, which is not empty.
        let Some(base) = NonNull::new(unsafe { std::alloc::alloc(layout) }) else {
            std::alloc::handle_alloc_error(layout);
        };
        let head = Compiled {
            phys: source.phys,
            context: source.context,
            onward: lifted.onward.unwrap_or(source.context),
            features: source.features,
            flags: source.flags,
            origin: Origin::First,
            refused: false,
            epoch: 0,
            stamp: None,
            watch: None,
            class: 0,
            part: shared::NO_PART,
            instructions: lifted.instructions,
            checks: 0,
            terminal: lifted.terminal,
            code: None,
            kept: compiled.is_none().then(|| lifted.keep()),
            frame_words: lifted.frame.len() as u32,
            digest: lifted.digest(),
            tables,
            base,
        };
        /// # Safety
        /// `list` fits the allocation of `base` at `offset`, aligned.
        unsafe fn fill<T: Copy>(base: NonNull<u8>, offset: usize, list: &[T]) {
            // SAFETY: the caller's promise.
            unsafe {
                let to = base.as_ptr().add(offset).cast();
                std::ptr::copy_nonoverlapping(list.as_ptr(), to, list.len());
            }
        }
        let [calls, generics, ops, kept_accesses, words, _] = tables.offsets();
        // SAFETY: the offsets are those of the lists in the layout of the
        // allocation, each aligned for its items (the assertions at
        // `Tables`), and the head is written before anything reads it.
        unsafe {
            fill(base, calls, &numbers.kept_calls);
            fill(base, generics, &numbers.kept_generics);
            fill(base, ops, &numbers.kept_ops);
            fill(base, kept_accesses, accesses);
            fill(base, words, &lifted.words);
            base.cast::<Compiled>().write(head);
        }
        Some(Self(base.cast()))
    }
}

impl std::ops::Deref for BlockBox {
    type Target = Compiled;

    #[inline(always)]
    fn deref(&self) -> &Compiled {
        // SAFETY: the record is whole and this owns it.
        unsafe { self.0.as_ref() }
    }
}

impl std::ops::DerefMut for BlockBox {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut Compiled {
        // SAFETY: as above.
        unsafe { self.0.as_mut() }
    }
}

impl Drop for BlockBox {
    fn drop(&mut self) {
        let layout = self.tables.layout();
        // SAFETY: `new` made the allocation with this layout, and the lists
        // hold nothing to drop.
        unsafe {
            self.0.drop_in_place();
            std::alloc::dealloc(self.0.as_ptr().cast(), layout);
        }
    }
}
