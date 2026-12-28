//! GP-f step 3 (GZ17): the subgroup instructions of a kernel, emulated as
//! GD13 decides.
//!
//! An AGX subgroup is 32 threads in the order of the thread index in the
//! group, and a quad four of them. Where the group is a tile of a pass, that
//! index follows the pixels ([`Bindings::tile_threads`](super::Bindings::tile_threads)). A host's subgroup has its own size and
//! order, so no host subgroup instruction is used. Each kernel with a
//! subgroup instruction gets a hidden array in work group memory, three
//! words a thread and one more word: at an instruction every thread of the
//! group writes its operand, its second operand (the index of a `shuffle`)
//! and whether it is active into its slot, passes a control barrier, reads
//! the slots of its subgroup or quad, computes the result, and passes a
//! second barrier, so that the next instruction's writes do not reach a slot
//! that a thread still reads. A thread is active when the execution flag of
//! slice 2 is set and it is inside the global size (the guard of GZ15
//! clears a flag instead of returning, as for a barrier). The result is
//! written under the execution flag, as any other instruction's.
//!
//! The host needs every thread of the group at both barriers (GR10). The
//! translator gives that by construction: an exchange is never left inside
//! a selection. A run of instructions is a selection on the execution flag
//! ([`super::flow`]), so the run is cut before an exchange and opened again
//! after it, as for a derivative. A thread group barrier is taken out of the
//! selection the same way. A loop of slice 2 repeats while its thread is
//! active; a loop that holds an exchange or a barrier, at any depth, repeats
//! while any thread of the group is active, which is one more exchange of a
//! single word ([`Tx::group_any`]). An inactive thread that goes round again
//! runs only the control flow instructions, which leave it inactive, as the
//! GPU's `jmp_exec_any` does for an inactive thread of an active subgroup.
//!
//! The semantics are those of the applegpu documentation (Dougall Johnson,
//! `docs.html`) and of the forms Mesa's compiler writes
//! (`agx_compile.c`, `agx_nir_lower_subgroups.c`,
//! `agx_lower_divergent_shuffle.c`), read for facts under D3:
//!
//! - **`ballot`** sets bit `k` of its result for each active thread `k` of
//!   the subgroup whose comparison holds; the alias without sources is the
//!   mask of the active threads. The quad form gives the four bits of the
//!   quad, from bit 0 (its result is 16 bits, and Mesa compares it only
//!   with zero). `fcmp_ballot` compares floats under the float condition of
//!   its four bits.
//! - **`shuffle`** without an operation reads the operand of another
//!   thread. The GPU chooses one lane in each quad, the OR of the low two
//!   bits of the index of every thread of that quad, active or not, and a
//!   thread reads the lane its index's quad chose: Mesa keeps the index of
//!   an inactive thread zero (`r0h`) for that reason. The emulation does the
//!   same with each thread's own registers, which an inactive thread keeps.
//!   The quad form chooses the lane inside the thread's own quad, and its
//!   `xor` reads the thread's own lane XOR the index (`quad_swap_*`). Its
//!   `down` reads the lane that is the index above the thread's own, and `up`
//!   the lane below (G2561, card #3640); where the quad has no such lane, the
//!   thread keeps its own operand. Measured on an M1 with a Metal kernel of
//!   our own (`quad_shuffle_down` and `quad_shuffle_up` by 1, 2 and 3). The
//!   other operations of the SIMD group and `rotate` are lowered by Mesa to
//!   the plain form (`lower_relative_shuffle`) and are refused by name.
//! - **`quad` and `simd`** fold their operation over the active threads of
//!   the quad or subgroup, in lane order; with `prefix` over the active
//!   threads below the thread's lane, from the operation's identity (the
//!   exclusive scan of NIR). A 16-bit operand is folded in 16 bits: a half
//!   float for the float operations, a sign-extended value for `smin` and
//!   `smax`.
//! - **The registers of the active threads**: the index of a thread among
//!   the active threads of its subgroup or quad, and their count.
//!   `thread_index_in_simdgroup` and `simdgroup_index_in_threadgroup` need
//!   no exchange: they are the thread's index modulo 32 and divided by 32.
//!
//! Outside a kernel ("GX15 narrowed" of GS1-GPU.md, GD26, MD18) the SIMD
//! group of a vertex program's thread, and of a fragment program's thread
//! where the program has no instruction of the quad, is the thread alone at
//! lane 0: every value comes from the thread's own registers
//! ([`Tx::alone`], [`Tx::thread_alone`]), with no exchange and no barrier.
//! The group is chosen before translation ([`group`]); a fragment program
//! with an instruction of the quad and `simdgroup_index_in_threadgroup`
//! outside a kernel are refused by name. The one form a fragment program
//! takes from its quad is the swap with a constant lane, by the host's own
//! (G377, [`quad_swap_lane`]).

use super::{Hoisted, Stage, TranslateError, Tx, outside};
use crate::isa::{FCOND, ICOND, Instr, Kind, Op, Operand, QUAD, SHUFFLE_OP, SUBOP, enum_name};
use crate::program::Program;
use crate::spirv::{Id, Type, num, op, u32_type};

const SC_WORKGROUP: u32 = 4;
const OP_CONTROL_BARRIER: u16 = 224;
const OP_ATOMIC_OR: u16 = 241;
const SCOPE_WORKGROUP: u32 = 2;
const SCOPE_SUBGROUP: u32 = 3;
/// `AcquireRelease | WorkgroupMemory`.
const EXCHANGE_SEMANTICS: u32 = 0x8 | 0x100;

/// The special registers that need the active threads of the subgroup.
fn active_sr(code: u32) -> bool {
    (56..=59).contains(&code)
}

/// GD26 ("GX15 narrowed" of GS1-GPU.md, GZ28x and GZ28x2): the special
/// registers a vertex or fragment program reads with its thread alone as the
/// SIMD group, at lane 0: `thread_index_in_simdgroup` (52), the index among
/// the active threads (58) and their count (59), and in a vertex program the
/// quad's two (56, 57), which a fragment program does not reach ([`group`]).
/// The two that Mesa's rewrite of an atomic on one address writes into every
/// stage (GF46) are 58, `elect` as `active_thread_index_in_simdgroup == 0`,
/// and 59, the count of a ballot of `true`: each thread then does its own
/// atomic with its own operand, which is the program before the rewrite.
/// `simdgroup_index_in_threadgroup` (53) stays refused outside a kernel.
pub(super) fn alone_sr(code: u32) -> bool {
    matches!(code, 52 | 56..=59)
}

/// The SIMD group of a program's threads ("GX15 narrowed"), chosen before
/// translation (ADR-0003).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Group {
    /// A kernel: 32 threads in the order of the thread index, and their
    /// quads, through the exchange of GD13.
    Exchange,
    /// GD26: the thread alone, at lane 0, in a vertex program and in a
    /// fragment program without an instruction of the quad.
    Alone,
}

/// Whether `ins` is an instruction of the quad: `quad`, the quad forms of
/// the ballots and of `shuffle`, and the quad's two registers.
fn is_quad(ins: &Instr) -> bool {
    is_exchange(ins) && Tx::quad_window(ins)
}

/// G377 (card #3018, question 32 of the operator): the constant that a
/// `shuffle` in the quad with `xor` gives the thread's lane, when it names
/// another lane: 1 is the neighbour in x, 2 the one in y and 3 the one in
/// both. A fragment program takes this one form from its quad.
pub(super) fn quad_swap_lane(ins: &Instr) -> Option<u32> {
    let xor = ins.op == Op::Shuffle
        && Tx::quad_window(ins)
        && enum_name(SHUFFLE_OP, ins.modifier("op").unwrap_or(0)) == Some("xor")
        && ins.modifier("rotate") == Some(0);
    let index = ins.srcs.get(1).filter(|_| xor)?;
    let lane = u32::try_from(index.value).ok()?;
    (index.kind == Kind::Imm && (1..=3).contains(&lane)).then_some(lane)
}

/// The group of `program`'s threads for `stage`: GD13's exchange in a
/// kernel, GD26's thread alone in a vertex or fragment program. A fragment
/// program with an instruction of the quad is refused at that instruction
/// by name: GD27 would read the quad through derivatives, which the
/// operator did not take (MD18: GQ13 O1), but for the swap with a constant
/// lane ([`quad_swap_lane`]) in the main part, outside a loop, whose passes
/// the threads of a quad need not share. An end-of-tile program has no
/// group, and its subgroup instructions are refused where they stand.
pub(super) fn group(program: &Program, stage: Stage) -> Result<Option<Group>, TranslateError> {
    match stage {
        Stage::Kernel => Ok(Some(Group::Exchange)),
        Stage::Vertex => Ok(Some(Group::Alone)),
        Stage::Compute => Ok(None),
        Stage::Fragment => {
            for (code, part) in [
                (program.preamble.as_deref(), "preamble"),
                (Some(&program.main[..]), "main"),
            ] {
                let code = code.unwrap_or_default();
                let swaps = part == "main" && !code.iter().any(|i| i.op == Op::JmpAny);
                if let Some(ins) = code
                    .iter()
                    .find(|i| is_quad(i) && !(swaps && quad_swap_lane(i).is_some()))
                {
                    return Err(outside(
                        ins,
                        part,
                        "an instruction of the quad in a fragment program, refused (GX15, MD18: GQ13 O1)",
                    ));
                }
            }
            Ok(Some(Group::Alone))
        }
    }
}

/// Whether an instruction is an exchange of GD13: it needs the values of
/// other threads of its subgroup or quad.
pub(super) fn is_exchange(ins: &Instr) -> bool {
    match ins.op {
        Op::Ballot | Op::IcmpBallot | Op::FcmpBallot | Op::Shuffle | Op::Quad | Op::Simd => true,
        Op::Mfsr => ins.modifier("sr").is_some_and(active_sr),
        _ => false,
    }
}

/// Whether a program has an exchange.
pub(super) fn has_exchange(program: &Program) -> bool {
    program
        .preamble
        .iter()
        .flatten()
        .chain(&program.main)
        .any(is_exchange)
}

/// The threads of a group of `local` size.
pub(super) fn group_threads(local: [u32; 3]) -> u32 {
    local.iter().map(|n| (*n).max(1)).product()
}

/// The bytes of work group memory the hidden array of GD13 takes for a
/// group of `threads`.
pub fn exchange_bytes(threads: u32) -> u32 {
    (3 * threads + 1) * 4
}

/// The fold of a subgroup operation.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fold {
    And,
    Or,
    Xor,
    Iadd,
    Smin,
    Smax,
    Umin,
    Umax,
    Fadd,
    Fmul,
    Fmin,
    Fmax,
}

impl Fold {
    fn of(name: &str) -> Option<Fold> {
        Some(match name {
            "and" => Fold::And,
            "or" => Fold::Or,
            "xor" => Fold::Xor,
            "iadd" => Fold::Iadd,
            "smin" => Fold::Smin,
            "smax" => Fold::Smax,
            "umin" => Fold::Umin,
            "umax" => Fold::Umax,
            "fadd" => Fold::Fadd,
            "fmul" => Fold::Fmul,
            "fmin" => Fold::Fmin,
            "fmax" => Fold::Fmax,
            _ => return None,
        })
    }

    fn float(self) -> bool {
        matches!(self, Fold::Fadd | Fold::Fmul | Fold::Fmin | Fold::Fmax)
    }

    /// The identity, as the bits of the operand's width: a 16-bit signed
    /// value sign-extended, a half float in the low half.
    fn identity(self, size: u8) -> u32 {
        let half = size == 16;
        match self {
            Fold::And | Fold::Umin => {
                if half {
                    0xffff
                } else {
                    u32::MAX
                }
            }
            Fold::Or | Fold::Xor | Fold::Iadd | Fold::Umax => 0,
            Fold::Smin => {
                if half {
                    0x7fff
                } else {
                    i32::MAX as u32
                }
            }
            Fold::Smax => {
                if half {
                    0xffff_8000
                } else {
                    i32::MIN as u32
                }
            }
            Fold::Fadd => 0,
            Fold::Fmul => {
                if half {
                    0x3c00
                } else {
                    1f32.to_bits()
                }
            }
            Fold::Fmin => {
                if half {
                    0x7c00
                } else {
                    f32::INFINITY.to_bits()
                }
            }
            Fold::Fmax => {
                if half {
                    0xfc00
                } else {
                    f32::NEG_INFINITY.to_bits()
                }
            }
        }
    }
}

/// What a thread writes into its slot for one exchange.
struct Operands {
    a: Id,
    b: Id,
}

impl Tx<'_> {
    /// The hidden array of GD13: three words a thread, then the word of
    /// [`Tx::group_any`].
    fn slots(&mut self) -> Id {
        if let Some(v) = self.ks.slots {
            return v;
        }
        let threads = group_threads(self.bindings.local_size);
        let v = self.m.variable(
            SC_WORKGROUP,
            &Type::Array(Box::new(u32_type()), 3 * threads + 1),
        );
        self.ks.slots = Some(v);
        self.iface.exchange_bytes = exchange_bytes(threads);
        v
    }

    fn slot_ptr(&mut self, index: Id) -> Id {
        let var = self.slots();
        self.m.emit(
            op::ACCESS_CHAIN,
            &Type::Pointer(SC_WORKGROUP, Box::new(u32_type())),
            &[var, index],
        )
    }

    fn exchange_barrier(&mut self) {
        let scope = self.m.constant_u32(SCOPE_WORKGROUP);
        let semantics = self.m.constant_u32(EXCHANGE_SEMANTICS);
        self.m
            .emit_void(OP_CONTROL_BARRIER, &[scope, scope, semantics]);
    }

    /// Whether the thread takes part in an exchange: its execution flag
    /// and the flag of the guard.
    fn exchange_active(&mut self) -> Id {
        let b = Type::Bool;
        let exec = match self.exec {
            Some(var) => self.m.emit(op::LOAD, &b, &[var]),
            None => self.m.constant_bool(true),
        };
        match self.ks.active {
            Some(var) => {
                let g = self.m.emit(op::LOAD, &b, &[var]);
                self.m.emit(op::LOGICAL_AND, &b, &[exec, g])
            }
            None => exec,
        }
    }

    /// The thread's index in its group.
    fn thread_index(&mut self) -> Id {
        self.kernel_sr(51).expect("thread_index_in_threadgroup")
    }

    /// GR10: whether any thread of the group is active, by one exchange of
    /// a word that the first thread clears and every active thread sets.
    pub(super) fn group_any(&mut self) -> Id {
        let u = u32_type();
        let b = Type::Bool;
        let threads = group_threads(self.bindings.local_size);
        let word = self.m.constant_u32(3 * threads);
        let zero = self.m.constant_u32(0);
        let one = self.m.constant_u32(1);
        let active = self.exchange_active();
        let index = self.thread_index();
        self.exchange_barrier();
        let first = self.m.emit(op::I_EQUAL, &b, &[index, zero]);
        let then = self.m.id();
        let merge = self.m.id();
        self.m.emit_void(op::SELECTION_MERGE, &[merge, 0]);
        self.m
            .emit_void(op::BRANCH_CONDITIONAL, &[first, then, merge]);
        self.m.label(then);
        let ptr = self.slot_ptr(word);
        self.m.emit_void(op::STORE, &[ptr, zero]);
        self.m.emit_void(op::BRANCH, &[merge]);
        self.m.label(merge);
        self.exchange_barrier();
        let then = self.m.id();
        let merge = self.m.id();
        self.m.emit_void(op::SELECTION_MERGE, &[merge, 0]);
        self.m
            .emit_void(op::BRANCH_CONDITIONAL, &[active, then, merge]);
        self.m.label(then);
        let ptr = self.slot_ptr(word);
        let scope = self.m.constant_u32(SCOPE_WORKGROUP);
        let relaxed = self.m.constant_u32(0);
        self.m.emit(OP_ATOMIC_OR, &u, &[ptr, scope, relaxed, one]);
        self.m.emit_void(op::BRANCH, &[merge]);
        self.m.label(merge);
        self.exchange_barrier();
        let ptr = self.slot_ptr(word);
        let v = self.m.emit(op::LOAD, &u, &[ptr]);
        self.m.emit(op::I_NOT_EQUAL, &b, &[v, zero])
    }

    /// A 16-bit or 32-bit operand of an exchange as 32 bits, a 16-bit one
    /// sign-extended when `signed`.
    fn exchange_read(&mut self, o: &Operand, signed: bool) -> Result<Id, String> {
        if !matches!(o.kind, Kind::Reg | Kind::Uniform | Kind::Imm) || o.size > 32 {
            return Err("an operand that is not a 16-bit or 32-bit value".into());
        }
        self.read(o, 0, signed).ok_or_else(|| "operand".into())
    }

    /// The operands a thread puts in its slot for `ins`.
    fn operands(&mut self, ins: &Instr) -> Result<Operands, String> {
        let zero = self.m.constant_u32(0);
        let one = self.m.constant_u32(1);
        let u = u32_type();
        Ok(match ins.op {
            Op::Ballot => Operands { a: one, b: zero },
            Op::IcmpBallot => {
                let cond = ins.modifier("condition").unwrap_or(0);
                enum_name(ICOND, cond).ok_or("condition")?;
                let c = self.icmp(cond, &ins.srcs[0], &ins.srcs[1])?;
                let a = self.m.emit(op::SELECT, &u, &[c, one, zero]);
                Operands { a, b: zero }
            }
            Op::FcmpBallot => {
                if ins.srcs.iter().any(|s| s.abs || s.neg) {
                    return Err(
                        "a float source with abs or neg, which AGX2 and Mesa's packer place differently"
                            .into(),
                    );
                }
                let cond = ins.modifier("condition").unwrap_or(0);
                if enum_name(FCOND, cond).is_none() {
                    return Err(format!("the float condition {cond}"));
                }
                let x = self.read_float(&ins.srcs[0]).ok_or("first source")?;
                let y = self.read_float(&ins.srcs[1]).ok_or("second source")?;
                let c = self.fcmp(cond, x, y)?;
                let a = self.m.emit(op::SELECT, &u, &[c, one, zero]);
                Operands { a, b: zero }
            }
            Op::Shuffle => {
                let a = self.exchange_read(&ins.srcs[0], false)?;
                let b = self.exchange_read(&ins.srcs[1], false)?;
                Operands { a, b }
            }
            Op::Quad | Op::Simd => {
                let fold = self.fold(ins)?;
                let signed = matches!(fold, Fold::Smin | Fold::Smax);
                let a = self.exchange_read(&ins.srcs[0], signed)?;
                Operands { a, b: zero }
            }
            _ => Operands { a: zero, b: zero },
        })
    }

    fn fold(&self, ins: &Instr) -> Result<Fold, String> {
        let name = enum_name(SUBOP, ins.modifier("op").unwrap_or(u32::MAX)).ok_or("operation")?;
        Fold::of(name).ok_or_else(|| format!("the operation {name}"))
    }

    /// Whether `ins` works on its quad rather than its subgroup.
    fn quad_window(ins: &Instr) -> bool {
        match ins.op {
            Op::Quad => true,
            Op::Simd => false,
            Op::Mfsr => matches!(ins.modifier("sr"), Some(56 | 57)),
            _ => enum_name(QUAD, ins.modifier("quad").unwrap_or(1)) == Some("quad"),
        }
    }

    /// The forms of `shuffle` that are emulated: no `rotate`, and the plain
    /// form, or any operation in the quad.
    fn shuffle_form(ins: &Instr) -> Result<(), String> {
        if ins.op != Op::Shuffle {
            return Ok(());
        }
        let mode = enum_name(SHUFFLE_OP, ins.modifier("op").unwrap_or(0)).unwrap_or("?");
        let quad = Self::quad_window(ins);
        if ins.modifier("rotate") != Some(0) {
            return Err("a shuffle with rotate, which Mesa's compiler does not write".into());
        }
        if !(mode.is_empty() || quad) {
            return Err(format!(
                "a SIMD shuffle {mode}, which Mesa lowers to the plain shuffle"
            ));
        }
        Ok(())
    }

    /// A subgroup instruction of GD26, the thread alone at lane 0, by the
    /// table of "GX15 narrowed": no exchange, no barrier and no host
    /// feature. Active is the execution flag, which guards the write, so
    /// the thread is active wherever this result is written:
    ///
    /// - a ballot gives bit 0, the thread's condition (1 for the alias
    ///   without sources, the mask of the active threads);
    /// - `simd` and `quad` without `prefix` give the operand, the fold of
    ///   one lane, and with `prefix` the identity of the operation, the
    ///   exclusive scan of no lane below;
    /// - `shuffle` gives the operand: the only lane is the thread's own, and
    ///   Vulkan leaves a read of a lane that is not active undefined.
    ///
    /// The quad forms are the same in a vertex program; a fragment program
    /// with one does not reach here ([`group`]).
    fn alone(&mut self, ins: &Instr) -> Result<Id, String> {
        Ok(match ins.op {
            Op::Ballot => self.m.constant_u32(1),
            Op::IcmpBallot | Op::FcmpBallot => self.operands(ins)?.a,
            Op::Shuffle => {
                Self::shuffle_form(ins)?;
                // The index is read for its form only, as the exchange's.
                self.exchange_read(&ins.srcs[1], false)?;
                self.exchange_read(&ins.srcs[0], false)?
            }
            Op::Quad | Op::Simd => {
                let fold = self.fold(ins)?;
                if ins.modifier("prefix").unwrap_or(0) != 0 {
                    let size = ins.srcs[0].size.min(32);
                    self.m.constant_u32(fold.identity(size))
                } else {
                    let signed = matches!(fold, Fold::Smin | Fold::Smax);
                    self.exchange_read(&ins.srcs[0], signed)?
                }
            }
            _ => return Err("not a subgroup instruction".into()),
        })
    }

    /// G377: the operand of `ins`, a [`quad_swap_lane`], in the neighbour
    /// that it names, by the host's quad swap, which copies its bits. The
    /// host's quads are at even pixels as the GPU's are, and the helper
    /// invocations take part.
    pub(super) fn quad_swap(&mut self, ins: &Instr) -> Result<Id, String> {
        let lane = quad_swap_lane(ins).ok_or("no swap of the quad")?;
        self.m.capability(num::CAP_GROUP);
        self.m.capability(num::CAP_GROUP_QUAD);
        self.iface.quad_swaps = true;
        let v = self.exchange_read(&ins.srcs[0], false)?;
        Ok(self.swapped(v, lane))
    }

    /// The 32-bit value `v` of the thread's neighbour `lane` in its quad.
    pub(super) fn swap_in_quad(&mut self, v: Id, lane: u32) -> Id {
        self.m.capability(num::CAP_GROUP);
        self.m.capability(num::CAP_GROUP_QUAD);
        self.iface.quad_swaps = true;
        self.swapped(v, lane)
    }

    fn swapped(&mut self, v: Id, lane: u32) -> Id {
        let scope = self.m.constant_u32(SCOPE_SUBGROUP);
        let direction = self.m.constant_u32(lane - 1);
        self.m
            .emit(op::QUAD_SWAP, &u32_type(), &[scope, v, direction])
    }

    /// The exchange of `ins` (GD13): every thread of the group writes its
    /// slot, passes a barrier, computes the result from the slots of its
    /// window and passes a second barrier. Gives the result as 32 bits, for
    /// the instruction to write under the execution flag.
    pub(super) fn exchange(&mut self, ins: &Instr) -> Result<Id, String> {
        if self.stage != Stage::Kernel {
            return Err("a subgroup instruction outside a kernel (GD13)".into());
        }
        Self::shuffle_form(ins)?;
        let u = u32_type();
        let b = Type::Bool;
        let threads = group_threads(self.bindings.local_size);
        let operands = self.operands(ins)?;
        let active = self.exchange_active();
        let zero = self.m.constant_u32(0);
        let one = self.m.constant_u32(1);
        let three = self.m.constant_u32(3);
        let index = self.thread_index();
        let flag = self.m.emit(op::SELECT, &u, &[active, one, zero]);
        let at = self.m.emit(op::I_MUL, &u, &[index, three]);
        for (k, v) in [operands.a, operands.b, flag].into_iter().enumerate() {
            let off = self.m.constant_u32(k as u32);
            let i = self.m.emit(op::I_ADD, &u, &[at, off]);
            let ptr = self.slot_ptr(i);
            self.m.emit_void(op::STORE, &[ptr, v]);
        }
        self.exchange_barrier();
        let quad = Self::quad_window(ins);
        let width: u32 = if quad { 4 } else { 32 };
        let low = self.m.constant_u32(width - 1);
        let not_low = self.m.emit(op::NOT, &u, &[low]);
        let base = self.m.emit(op::BITWISE_AND, &u, &[index, not_low]);
        let lane = self.m.emit(op::BITWISE_AND, &u, &[index, low]);
        let result = match ins.op {
            Op::Shuffle => self.shuffle_result(ins, base, lane, threads, quad)?,
            _ => {
                // The lanes of the window, read in order. Where the group
                // is a whole number of windows every lane exists.
                let whole = threads.is_multiple_of(width);
                let mut lanes = Vec::new();
                for k in 0..width {
                    let kk = self.m.constant_u32(k);
                    let t = self.m.emit(op::I_ADD, &u, &[base, kk]);
                    let (a, on) = if whole {
                        let a = self.slot_word(t, 0);
                        let act = self.slot_word(t, 2);
                        (a, self.m.emit(op::I_NOT_EQUAL, &b, &[act, zero]))
                    } else {
                        let (exists, a, act) = self.lane_slot(t, threads);
                        let on = self.m.emit(op::I_NOT_EQUAL, &b, &[act, zero]);
                        (a, self.m.emit(op::LOGICAL_AND, &b, &[on, exists]))
                    };
                    lanes.push((k, a, on, kk));
                }
                // Whether a lane is below the thread's, where it is asked.
                let below = |t: &mut Self, kk: Id| t.m.emit(op::U_LESS_THAN, &b, &[kk, lane]);
                match ins.op {
                    Op::Ballot | Op::IcmpBallot | Op::FcmpBallot => {
                        let mut acc = zero;
                        for (k, a, on, _) in &lanes {
                            let set = self.m.emit(op::I_NOT_EQUAL, &b, &[*a, zero]);
                            let set = self.m.emit(op::LOGICAL_AND, &b, &[set, *on]);
                            let bit = self.m.constant_u32(1 << k);
                            let bit = self.m.emit(op::SELECT, &u, &[set, bit, zero]);
                            acc = self.m.emit(op::BITWISE_OR, &u, &[acc, bit]);
                        }
                        acc
                    }
                    Op::Mfsr => {
                        let count = matches!(ins.modifier("sr"), Some(57 | 59));
                        let mut acc = zero;
                        for (_, _, on, kk) in &lanes {
                            let take = if count {
                                *on
                            } else {
                                let below = below(self, *kk);
                                self.m.emit(op::LOGICAL_AND, &b, &[*on, below])
                            };
                            let add = self.m.emit(op::SELECT, &u, &[take, one, zero]);
                            acc = self.m.emit(op::I_ADD, &u, &[acc, add]);
                        }
                        acc
                    }
                    _ => {
                        let fold = self.fold(ins)?;
                        let size = ins.srcs[0].size.min(32);
                        let prefix = ins.modifier("prefix").unwrap_or(0) != 0;
                        let mut acc = self.m.constant_u32(fold.identity(size));
                        for (_, a, on, kk) in &lanes {
                            let take = if prefix {
                                let below = below(self, *kk);
                                self.m.emit(op::LOGICAL_AND, &b, &[*on, below])
                            } else {
                                *on
                            };
                            let next = self.fold_step(fold, size, acc, *a);
                            acc = self.m.emit(op::SELECT, &u, &[take, next, acc]);
                        }
                        acc
                    }
                }
            }
        };
        self.exchange_barrier();
        Ok(result)
    }

    /// The slot of the thread at index `t` of the group: whether the thread
    /// exists, its operand, and its flag (0 where it does not exist).
    fn lane_slot(&mut self, t: Id, threads: u32) -> (Id, Id, Id) {
        let u = u32_type();
        let b = Type::Bool;
        let n = self.m.constant_u32(threads);
        let zero = self.m.constant_u32(0);
        let exists = self.m.emit(op::U_LESS_THAN, &b, &[t, n]);
        let t = self.m.emit(op::SELECT, &u, &[exists, t, zero]);
        let a = self.slot_word(t, 0);
        let a = self.m.emit(op::SELECT, &u, &[exists, a, zero]);
        let act = self.slot_word(t, 2);
        let act = self.m.emit(op::SELECT, &u, &[exists, act, zero]);
        (exists, a, act)
    }

    /// Word `k` of the slot of thread `t`, which exists.
    fn slot_word(&mut self, t: Id, k: u32) -> Id {
        let u = u32_type();
        let three = self.m.constant_u32(3);
        let at = self.m.emit(op::I_MUL, &u, &[t, three]);
        let at = if k == 0 {
            at
        } else {
            let kk = self.m.constant_u32(k);
            self.m.emit(op::I_ADD, &u, &[at, kk])
        };
        let ptr = self.slot_ptr(at);
        self.m.emit(op::LOAD, &u, &[ptr])
    }

    /// Word `k` of the slot of thread `t`, 0 where it does not exist.
    fn slot_word_or_zero(&mut self, t: Id, k: u32, threads: u32) -> Id {
        let u = u32_type();
        let n = self.m.constant_u32(threads);
        let zero = self.m.constant_u32(0);
        let exists = self.m.emit(op::U_LESS_THAN, &Type::Bool, &[t, n]);
        let t = self.m.emit(op::SELECT, &u, &[exists, t, zero]);
        let w = self.slot_word(t, k);
        self.m.emit(op::SELECT, &u, &[exists, w, zero])
    }

    /// The value a `shuffle` reads (see the module's documentation).
    fn shuffle_result(
        &mut self,
        ins: &Instr,
        base: Id,
        lane: Id,
        threads: u32,
        quad: bool,
    ) -> Result<Id, String> {
        let u = u32_type();
        let index = self.thread_index();
        let own_b = self.slot_word(index, 1);
        let mode = enum_name(SHUFFLE_OP, ins.modifier("op").unwrap_or(0)).unwrap_or("");
        let three = self.m.constant_u32(3);
        let source = if mode == "xor" {
            // quad_swap_*: the thread's own lane in its quad XOR the index.
            let x = self.m.emit(op::BITWISE_XOR, &u, &[lane, own_b]);
            let x = self.m.emit(op::BITWISE_AND, &u, &[x, three]);
            self.m.emit(op::I_ADD, &u, &[base, x])
        } else if mode == "down" || mode == "up" {
            let step = if mode == "down" { op::I_ADD } else { op::I_SUB };
            let x = self.m.emit(step, &u, &[lane, own_b]);
            let outside = self.m.emit(op::U_GREATER_THAN, &Type::Bool, &[x, three]);
            let x = self.m.emit(op::SELECT, &u, &[outside, lane, x]);
            self.m.emit(op::I_ADD, &u, &[base, x])
        } else {
            // The quad whose lane is read: the thread's own (quad), or the
            // one its index names in the subgroup.
            let quad_start = if quad {
                base
            } else {
                let mask = self.m.constant_u32(0x1c);
                let q = self.m.emit(op::BITWISE_AND, &u, &[own_b, mask]);
                self.m.emit(op::I_ADD, &u, &[base, q])
            };
            let mut chosen = self.m.constant_u32(0);
            for j in 0..4 {
                let jj = self.m.constant_u32(j);
                let t = self.m.emit(op::I_ADD, &u, &[quad_start, jj]);
                let bj = self.slot_word_or_zero(t, 1, threads);
                let bj = self.m.emit(op::BITWISE_AND, &u, &[bj, three]);
                chosen = self.m.emit(op::BITWISE_OR, &u, &[chosen, bj]);
            }
            self.m.emit(op::I_ADD, &u, &[quad_start, chosen])
        };
        let value = self.slot_word_or_zero(source, 0, threads);
        Ok(value)
    }

    /// One step of a fold: `acc` with the lane's `a`, both as the bits of
    /// an operand of `size`.
    fn fold_step(&mut self, fold: Fold, size: u8, acc: Id, a: Id) -> Id {
        let u = u32_type();
        let b = Type::Bool;
        let int = Type::Int {
            width: 32,
            signed: true,
        };
        if fold.float() {
            let (x, y) = if size == 16 {
                (self.half_to_float(acc), self.half_to_float(a))
            } else {
                (
                    self.m.emit(op::BITCAST, &Type::Float, &[acc]),
                    self.m.emit(op::BITCAST, &Type::Float, &[a]),
                )
            };
            let r = match fold {
                Fold::Fadd => self.m.emit(op::F_ADD, &Type::Float, &[x, y]),
                Fold::Fmul => self.m.emit(op::F_MUL, &Type::Float, &[x, y]),
                Fold::Fmin => {
                    let lt = self.m.emit(op::F_ORD_LESS_THAN, &b, &[y, x]);
                    self.m.emit(op::SELECT, &Type::Float, &[lt, y, x])
                }
                _ => {
                    let gt = self.m.emit(op::F_ORD_GREATER_THAN, &b, &[y, x]);
                    self.m.emit(op::SELECT, &Type::Float, &[gt, y, x])
                }
            };
            return if size == 16 {
                let glsl = self.m.glsl();
                let zero = self.m.constant_f32(0.0);
                let v2 = Type::Vector(Box::new(Type::Float), 2);
                let pair = self.m.emit(op::COMPOSITE_CONSTRUCT, &v2, &[r, zero]);
                self.m
                    .emit(op::EXT_INST, &u, &[glsl, num::GLSL_PACK_HALF_2X16, pair])
            } else {
                self.m.emit(op::BITCAST, &u, &[r])
            };
        }
        let (acc, a) = if size == 16 && !matches!(fold, Fold::Smin | Fold::Smax) {
            // A 16-bit value compares and adds in its 16 bits.
            let m = self.m.constant_u32(0xffff);
            (
                self.m.emit(op::BITWISE_AND, &u, &[acc, m]),
                self.m.emit(op::BITWISE_AND, &u, &[a, m]),
            )
        } else {
            (acc, a)
        };
        match fold {
            Fold::And => self.m.emit(op::BITWISE_AND, &u, &[acc, a]),
            Fold::Or => self.m.emit(op::BITWISE_OR, &u, &[acc, a]),
            Fold::Xor => self.m.emit(op::BITWISE_XOR, &u, &[acc, a]),
            Fold::Iadd => self.m.emit(op::I_ADD, &u, &[acc, a]),
            Fold::Umin | Fold::Umax => {
                let opcode = if fold == Fold::Umin {
                    op::U_LESS_THAN
                } else {
                    op::U_GREATER_THAN
                };
                let c = self.m.emit(opcode, &b, &[a, acc]);
                self.m.emit(op::SELECT, &u, &[c, a, acc])
            }
            _ => {
                let x = self.m.emit(op::BITCAST, &int, &[acc]);
                let y = self.m.emit(op::BITCAST, &int, &[a]);
                let opcode = if fold == Fold::Smin {
                    op::S_LESS_THAN
                } else {
                    op::S_GREATER_THAN
                };
                let c = self.m.emit(opcode, &b, &[y, x]);
                self.m.emit(op::SELECT, &u, &[c, a, acc])
            }
        }
    }

    /// A subgroup instruction: its exchange, taken ahead of the selection
    /// in a structured part ([`Hoisted::Value`]) or here in a straight one,
    /// and its result written.
    pub(super) fn subgroup(&mut self, ins: &Instr) -> Result<(), String> {
        let v = match self.hoisted.take() {
            Some(Hoisted::Value(v)) => v,
            Some(other) => {
                self.hoisted = Some(other);
                return Err("an exchange with the derivatives of a sample".into());
            }
            None if self.stage == Stage::Fragment && quad_swap_lane(ins).is_some() => {
                self.quad_swap(ins)?
            }
            None if self.group == Some(Group::Alone) => self.alone(ins)?,
            None => self.exchange(ins)?,
        };
        let d = ins.dests[0];
        if d.kind != Kind::Reg || d.size > 32 {
            return Err("a destination that is not a 16-bit or 32-bit register".into());
        }
        self.write(&d, 0, v).ok_or("dest")?;
        Ok(())
    }

    /// A register of [`alone_sr`] in a vertex or fragment program (GD26):
    /// `thread_index_in_simdgroup` (52) and the indices among the active
    /// threads (58, and the quad's 56 in a vertex program) are 0, the thread
    /// being the only lane, and the counts of the active threads (59, and the
    /// quad's 57) are 1 for an active thread and 0 for one that is not. The execution flag guards
    /// the write as any instruction's. What is left of "active" is the
    /// coverage form Mesa reads both in (`agx_validate.c`), as it reads
    /// `is_active_thread`: a helper invocation of a fragment program counts
    /// 0. A vertex program has none.
    pub(super) fn thread_alone(&mut self, code: u32) -> Id {
        match code {
            52 | 56 | 58 => self.m.constant_u32(0),
            _ if self.stage == Stage::Fragment => self.active_thread(),
            _ => self.m.constant_u32(1),
        }
    }

    /// `thread_index_in_simdgroup` (52) and `simdgroup_index_in_threadgroup`
    /// (53): the thread's index modulo 32 and divided by 32.
    pub(super) fn subgroup_position(&mut self, code: u32) -> Id {
        let u = u32_type();
        let index = self.thread_index();
        if code == 52 {
            let m = self.m.constant_u32(31);
            self.m.emit(op::BITWISE_AND, &u, &[index, m])
        } else {
            let five = self.m.constant_u32(5);
            self.m.emit(op::SHIFT_RIGHT_LOGICAL, &u, &[index, five])
        }
    }
}

#[cfg(test)]
#[path = "subgroup_tests.rs"]
mod tests;
