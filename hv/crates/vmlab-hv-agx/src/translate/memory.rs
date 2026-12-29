//! GP-f step 2 (GZ15): a kernel's atomics, its local memory and its
//! barriers, as Mesa's compiler writes them.
//!
//! - **Local memory** is one `Workgroup` array of 32-bit words, as long as
//!   the `USC Shared` word of the launch names ([`super::Bindings::local_bytes`],
//!   GF22). `lload` and `lstore` address it by a byte address, a 16-bit
//!   register or uniform or zero (`agx_local_base`), and an index that
//!   Mesa's compiler always writes as 0 (`agx_emit_local_load`), so any
//!   other index is refused by name. Each component of the mask is the next
//!   element of the format, `i8`, `i16` or `i32`; a converting format is
//!   refused. An 8-bit or 16-bit store is an atomic AND that clears its
//!   bits of the word and an atomic OR that sets them, so that threads that
//!   store neighbouring bytes of one word at the same time each keep their
//!   own (GH9 without the explicit layout of GD11, see `GZ15-REPORT.md`).
//!   A word past the array reads 0 and is not written.
//! - **`latomic`** is the atomic of SPIR-V on the word of its byte address,
//!   in work group scope, and **`atomic`** the atomic on the word of a
//!   64-bit address through the address table of GD4 (GD12), in device
//!   scope; the index of `atomic` counts 32-bit elements. Both are 32 bits
//!   (GF24). `atomic` runs in a fragment shader too (GZ28w), as the
//!   stores of a draw do. Where `atomic`'s address maps nothing or is not a multiple of
//!   four, nothing is written and the old value reads 0. A compare and
//!   exchange takes two registers: the new value, then the value compared
//!   (`agx_emit_atomic`).
//! - **`barrier`**, the thread group barrier, is `OpControlBarrier` in work
//!   group scope, which also makes the group's writes to local and device
//!   memory visible to the group (GP-f step 2). The twelve memory barriers
//!   of GF24 become no host code (GX13): a dispatch has ended before the
//!   next begins (GD9), a load or store by address in a kernel is
//!   `Volatile` (GZ13's F1), and a barrier carries the memory semantics.
//!   `unknown_barrier_1` and `unknown_barrier_2` are taken only in the one
//!   sequence in which Mesa writes them, for a memory barrier wider than
//!   the work group (`agx_compile.c`, `nir_intrinsic_barrier`), and refused
//!   anywhere else.
//! - **Threads past the global size.** A kernel with a barrier needs every
//!   invocation of its group at each barrier, so the guard of the global
//!   size does not return there: it clears a flag, and every write (`store`,
//!   `atomic`, `lstore`, `latomic`) of an invocation without the flag is
//!   skipped. Such an invocation still runs the program, which a GL
//!   dispatch never has (GZ14b's F5) and Mesa's own launches in threads may.

use super::{Stage, Tx, alu::u64_type};
use crate::isa::{ATOMIC, FORMAT, Instr, Kind, Op, Operand, enum_name};
use crate::program::Program;
use crate::spirv::{Id, Type, op, u32_type};

const SC_WORKGROUP: u32 = 4;
const SC_PHYSICAL_STORAGE_BUFFER: u32 = 5349;
const OP_CONVERT_U_TO_PTR: u16 = 120;
const OP_CONTROL_BARRIER: u16 = 224;
const SCOPE_DEVICE: u32 = 1;
const SCOPE_WORKGROUP: u32 = 2;
/// `AcquireRelease | UniformMemory | WorkgroupMemory`.
const BARRIER_SEMANTICS: u32 = 0x8 | 0x40 | 0x100;
const OP_MEMORY_BARRIER: u16 = 225;
/// `AcquireRelease | UniformMemory | ImageMemory`.
const MEMORY_BARRIER_SEMANTICS: u32 = 0x8 | 0x40 | 0x800;
/// [`MEMORY_BARRIER_SEMANTICS`]` | WorkgroupMemory`: every memory that a
/// kernel has.
const ALL_MEMORY_SEMANTICS: u32 = MEMORY_BARRIER_SEMANTICS | 0x100;
/// `AcquireRelease | UniformMemory`: the atomic that stands for a
/// fragment shader's memory barrier (GZ33g).
const FENCE_SEMANTICS: u32 = 0x8 | 0x40;
const OP_ATOMIC_EXCHANGE: u16 = 229;
pub(super) const OP_ATOMIC_I_ADD: u16 = 234;
const OP_ATOMIC_COMPARE_EXCHANGE: u16 = 230;
const OP_ATOMIC_AND: u16 = 240;
const OP_ATOMIC_OR: u16 = 241;

/// The sequence of memory barriers in which Mesa writes the two it names
/// unknown (GX13).
pub const DEVICE_SEQUENCE: [Op; 7] = [
    Op::MemoryBarrier,
    Op::UnknownBarrier1,
    Op::MemoryBarrier2,
    Op::DeviceBarrier2,
    Op::UnknownBarrier2,
    Op::MemoryBarrier3,
    Op::DeviceBarrier1,
];

/// Whether `op` is one of the memory barriers of GF24 (GX13).
pub(super) fn is_memory_barrier(op: Op) -> bool {
    matches!(
        op,
        Op::MemoryBarrier
            | Op::MemoryBarrier2
            | Op::MemoryBarrier3
            | Op::UnknownBarrier1
            | Op::UnknownBarrier2
            | Op::UnknownBarrier3
            | Op::DeviceBarrier1
            | Op::DeviceBarrier2
    )
}

/// Whether a part of a kernel has a thread group barrier.
pub(super) fn has_barrier(program: &Program) -> bool {
    program.main.iter().any(|i| i.op == Op::Barrier)
}

/// The first `unknown_barrier_1` or `unknown_barrier_2` of `code` that is
/// not in [`DEVICE_SEQUENCE`] at its place.
pub(super) fn stray_unknown_barrier(code: &[Instr]) -> Option<&Instr> {
    code.iter().enumerate().find_map(|(n, i)| {
        if !matches!(i.op, Op::UnknownBarrier1 | Op::UnknownBarrier2) {
            return None;
        }
        let at = DEVICE_SEQUENCE.iter().position(|o| *o == i.op)?;
        let fits = n
            .checked_sub(at)
            .and_then(|start| code.get(start..start + DEVICE_SEQUENCE.len()))
            .is_some_and(|run| run.iter().zip(DEVICE_SEQUENCE).all(|(i, o)| i.op == o));
        (!fits).then_some(i)
    })
}

/// The SPIR-V atomic of an AGX atomic operation.
fn atomic_opcode(op: &str) -> Option<u16> {
    Some(match op {
        "add" => 234,
        "sub" => 235,
        "xchg" => OP_ATOMIC_EXCHANGE,
        "cmpxchg" => OP_ATOMIC_COMPARE_EXCHANGE,
        "umin" => 237,
        "imin" => 236,
        "umax" => 239,
        "imax" => 238,
        "and" => OP_ATOMIC_AND,
        "or" => OP_ATOMIC_OR,
        "xor" => 242,
        _ => return None,
    })
}

impl Tx<'_> {
    fn kernel_only(&self, what: &str) -> Result<(), String> {
        if self.stage == Stage::Kernel {
            Ok(())
        } else {
            Err(format!("{what} outside a kernel"))
        }
    }

    /// Whether the invocation is inside the global size: always, in a
    /// kernel whose guard returns.
    fn active(&mut self) -> Option<Id> {
        let var = self.ks.active?;
        Some(self.m.emit(op::LOAD, &Type::Bool, &[var]))
    }

    /// `cond` and the flag of the guard.
    fn and_active(&mut self, cond: Id) -> Id {
        match self.active() {
            Some(a) => self.m.emit(op::LOGICAL_AND, &Type::Bool, &[cond, a]),
            None => cond,
        }
    }

    /// The words of local memory.
    fn local_words(&self) -> u32 {
        self.bindings.local_bytes.div_ceil(4).max(1)
    }

    fn local_var(&mut self) -> Id {
        if let Some(v) = self.ks.local {
            return v;
        }
        let words = self.local_words();
        let v = self
            .m
            .variable(SC_WORKGROUP, &Type::Array(Box::new(u32_type()), words));
        self.ks.local = Some(v);
        v
    }

    /// The byte address of a local memory access of elements of `size` bytes:
    /// the base and the index times its stride (G1120, card #3180). Measured
    /// on a real M1: the sum does not wrap at 16 bits, so an index past the
    /// memory reaches nothing, and a register index is zero-extended (G1002).
    fn local_address(&mut self, ins: &Instr, size: u32) -> Result<Id, String> {
        let [.., base, index] = ins.srcs[..] else {
            return Err("base and index".into());
        };
        let u = u32_type();
        let address = match base.kind {
            Kind::None => self.m.constant_u32(0),
            Kind::Reg | Kind::Uniform if base.size == 16 => {
                self.read(&base, 0, false).ok_or("base")?
            }
            _ => return Err("the base is not a 16-bit register or uniform".into()),
        };
        if index.kind == Kind::Imm && index.value == 0 {
            return Ok(address);
        }
        let stride = ins.modifier("stride").unwrap_or(0);
        if stride == 0 {
            return Err("an index of local memory other than 0, with no stride".into());
        }
        let unit = stride * size;
        let offset = match index.kind {
            Kind::Imm => self.m.constant_u32((index.value as u32).wrapping_mul(unit)),
            Kind::Reg if ins.modifier("index_zx") == Some(1) => {
                let v = self.read(&index, 0, false).ok_or("index")?;
                let unit = self.m.constant_u32(unit);
                self.m.emit(op::I_MUL, &u, &[v, unit])
            }
            _ => return Err("an index of local memory in a register, not zero-extended".into()),
        };
        Ok(self.m.emit(op::I_ADD, &u, &[address, offset]))
    }

    /// The word of local memory at byte address `address`: whether it is
    /// inside the array, and a pointer to it (to word 0 when it is not).
    fn local_word(&mut self, address: Id) -> (Id, Id) {
        let u = u32_type();
        let var = self.local_var();
        let two = self.m.constant_u32(2);
        let word = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &u, &[address, two]);
        let words = self.m.constant_u32(self.local_words());
        let inside = self.m.emit(op::U_LESS_THAN, &Type::Bool, &[word, words]);
        let zero = self.m.constant_u32(0);
        let word = self.m.emit(op::SELECT, &u, &[inside, word, zero]);
        let ptr = self.m.emit(
            op::ACCESS_CHAIN,
            &Type::Pointer(SC_WORKGROUP, Box::new(u)),
            &[var, word],
        );
        (inside, ptr)
    }

    /// The element size of a local memory format.
    pub(super) fn local_size(ins: &Instr) -> Result<u32, String> {
        match enum_name(FORMAT, ins.modifier("format").unwrap_or(0)) {
            Some("i8") => Ok(1),
            Some("i16") => Ok(2),
            Some("i32") => Ok(4),
            other => Err(format!(
                "the format {} converts, which only i8, i16 and i32 do not",
                other.unwrap_or("?")
            )),
        }
    }

    /// The bit offset in its word of the element at byte `address`, and the
    /// mask of an element of `size` bytes.
    pub(super) fn lane(&mut self, address: Id, size: u32) -> (Id, Id) {
        let u = u32_type();
        let low = self.m.constant_u32(4 - size);
        let off = self.m.emit(op::BITWISE_AND, &u, &[address, low]);
        let eight = self.m.constant_u32(8);
        let shift = self.m.emit(op::I_MUL, &u, &[off, eight]);
        let mask = self.m.constant_u32(((1u64 << (8 * size)) - 1) as u32);
        (shift, mask)
    }

    /// The address of component `n` of a local access.
    pub(super) fn element(&mut self, address: Id, n: u32, size: u32) -> Id {
        if n == 0 {
            return address;
        }
        let k = self.m.constant_u32(n * size);
        self.m.emit(op::I_ADD, &u32_type(), &[address, k])
    }

    pub(super) fn components(ins: &Instr, regs: &Operand) -> Result<u32, String> {
        let mask = ins.modifier("mask").unwrap_or(0);
        if mask == 0 || mask & (mask + 1) != 0 {
            return Err(format!("the mask {mask:#x} is not the first components"));
        }
        let n = mask.count_ones();
        if n != u32::from(regs.count) {
            return Err("the mask and the registers differ".into());
        }
        Ok(n)
    }

    pub(super) fn lload(&mut self, ins: &Instr) -> Result<(), String> {
        self.kernel_only("lload")?;
        let dest = ins.dests[0];
        let size = Self::local_size(ins)?;
        if dest.kind != Kind::Reg || (dest.size == 16 && size == 4) {
            return Err("a 32-bit element into 16-bit registers".into());
        }
        let n = Self::components(ins, &dest)?;
        let address = self.local_address(ins, size)?;
        let u = u32_type();
        for c in 0..n {
            let at = self.element(address, c, size);
            let (inside, ptr) = self.local_word(at);
            let word = self.m.emit(op::LOAD, &u, &[ptr]);
            let value = if size == 4 {
                word
            } else {
                let (shift, mask) = self.lane(at, size);
                let v = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &u, &[word, shift]);
                self.m.emit(op::BITWISE_AND, &u, &[v, mask])
            };
            let zero = self.m.constant_u32(0);
            let value = self.m.emit(op::SELECT, &u, &[inside, value, zero]);
            self.write(&dest, c as u16, value).ok_or("dest")?;
        }
        Ok(())
    }

    pub(super) fn lstore(&mut self, ins: &Instr) -> Result<(), String> {
        self.kernel_only("lstore")?;
        let value = ins.srcs[0];
        let size = Self::local_size(ins)?;
        if value.kind != Kind::Reg || (value.size == 16 && size == 4) {
            return Err("a 32-bit element from 16-bit registers".into());
        }
        let n = Self::components(ins, &value)?;
        let address = self.local_address(ins, size)?;
        let u = u32_type();
        for c in 0..n {
            let at = self.element(address, c, size);
            let (inside, ptr) = self.local_word(at);
            let v = self.read(&value, c as u16, false).ok_or("value")?;
            let write = self.and_active(inside);
            let then = self.m.id();
            let merge = self.m.id();
            self.m.emit_void(op::SELECTION_MERGE, &[merge, 0]);
            self.m
                .emit_void(op::BRANCH_CONDITIONAL, &[write, then, merge]);
            self.m.label(then);
            if size == 4 {
                self.m.emit_void(op::STORE, &[ptr, v]);
            } else {
                let (shift, mask) = self.lane(at, size);
                let bits = self.m.emit(op::BITWISE_AND, &u, &[v, mask]);
                let bits = self.m.emit(op::SHIFT_LEFT_LOGICAL, &u, &[bits, shift]);
                let hole = self.m.emit(op::SHIFT_LEFT_LOGICAL, &u, &[mask, shift]);
                let keep = self.m.emit(op::NOT, &u, &[hole]);
                let scope = self.m.constant_u32(SCOPE_WORKGROUP);
                let relaxed = self.m.constant_u32(0);
                self.m.emit(OP_ATOMIC_AND, &u, &[ptr, scope, relaxed, keep]);
                self.m.emit(OP_ATOMIC_OR, &u, &[ptr, scope, relaxed, bits]);
            }
            self.m.emit_void(op::BRANCH, &[merge]);
            self.m.label(merge);
        }
        Ok(())
    }

    /// The operation of an atomic, and its one or two operands.
    fn atomic_operands(&mut self, ins: &Instr, src: &Operand) -> Result<(u16, Vec<Id>), String> {
        let name = enum_name(ATOMIC, ins.modifier("op").unwrap_or(u32::MAX)).ok_or("operation")?;
        let opcode = atomic_opcode(name).ok_or("operation")?;
        if src.kind != Kind::Reg || src.size != 32 {
            return Err("the operand is not a 32-bit register".into());
        }
        let want = if opcode == OP_ATOMIC_COMPARE_EXCHANGE {
            2
        } else {
            1
        };
        if src.count != want {
            return Err("the operand registers do not fit the operation".into());
        }
        let mut operands = Vec::new();
        for i in 0..want {
            operands.push(self.read(src, u16::from(i), false).ok_or("operand")?);
        }
        Ok((opcode, operands))
    }

    /// The atomic `opcode` on `ptr` under `cond`, its old value into
    /// `dest`; 0 into `dest` where `cond` is false.
    fn atomic_at(
        &mut self,
        cond: Id,
        ptr: impl FnOnce(&mut Self) -> Id,
        scope: u32,
        opcode: u16,
        operands: &[Id],
        dest: &Operand,
    ) -> Result<(), String> {
        let u = u32_type();
        let then = self.m.id();
        let other = self.m.id();
        let merge = self.m.id();
        self.m.emit_void(op::SELECTION_MERGE, &[merge, 0]);
        self.m
            .emit_void(op::BRANCH_CONDITIONAL, &[cond, then, other]);
        self.m.label(then);
        let p = ptr(self);
        let scope = self.m.constant_u32(scope);
        let relaxed = self.m.constant_u32(0);
        let mut words = vec![p, scope, relaxed];
        if opcode == OP_ATOMIC_COMPARE_EXCHANGE {
            // Equal and unequal semantics, then the new value and the
            // value compared.
            words.extend([relaxed, operands[0], operands[1]]);
        } else {
            words.push(operands[0]);
        }
        let old = self.m.emit(opcode, &u, &words);
        if dest.kind != Kind::None {
            self.write(dest, 0, old).ok_or("dest")?;
        }
        self.m.emit_void(op::BRANCH, &[merge]);
        self.m.label(other);
        if dest.kind != Kind::None {
            let zero = self.m.constant_u32(0);
            self.write(dest, 0, zero).ok_or("dest")?;
        }
        self.m.emit_void(op::BRANCH, &[merge]);
        self.m.label(merge);
        Ok(())
    }

    /// The program changes guest memory by address.
    pub(super) fn writes_memory(&mut self) {
        self.iface.stores = true;
        self.iface.writes = true;
    }

    pub(super) fn latomic(&mut self, ins: &Instr) -> Result<(), String> {
        self.kernel_only("latomic")?;
        let (dest, src) = (ins.dests[0], ins.srcs[0]);
        let (opcode, operands) = self.atomic_operands(ins, &src)?;
        let address = self.local_address(ins, 4)?;
        let (inside, ptr) = self.local_word(address);
        let cond = self.and_active(inside);
        self.atomic_at(cond, |_| ptr, SCOPE_WORKGROUP, opcode, &operands, &dest)
    }

    pub(super) fn atomic(&mut self, ins: &Instr) -> Result<(), String> {
        // GZ28w: a fragment shader of a draw takes atomics on a storage
        // buffer too (GLSL's `atomicAdd` on a buffer), written as its
        // stores are (GZ26b2d): a draw that writes guest memory. A helper
        // invocation's atomic has no effect in Vulkan, as on the GPU. A
        // vertex shader's stays refused: the vertex stage may run a vertex
        // more than once, which repeats a store's value but not an
        // atomic's.
        match self.stage {
            Stage::Kernel => {}
            Stage::Fragment => self.writes_memory(),
            Stage::Vertex | Stage::Compute => {
                return Err("atomic outside a kernel or a fragment shader".into());
            }
        }
        let (dest, src, base, index) = (ins.dests[0], ins.srcs[0], ins.srcs[1], ins.srcs[2]);
        let (opcode, operands) = self.atomic_operands(ins, &src)?;
        if !matches!(base.kind, Kind::Reg | Kind::Uniform) || base.size != 64 {
            return Err("the base is not a 64-bit register or uniform pair".into());
        }
        let w = u64_type();
        let base = self.read_wide(&base).ok_or("base")?;
        let index = match index.kind {
            Kind::Imm => self.m.constant_u64(index.value as u64),
            Kind::Reg => {
                let v = self.read(&index, 0, false).ok_or("index")?;
                let extend = if index.sx {
                    op::S_CONVERT
                } else {
                    op::U_CONVERT
                };
                self.m.emit(extend, &w, &[v])
            }
            _ => return Err("index".into()),
        };
        let four = self.m.constant_u64(4);
        let offset = self.m.emit(op::I_MUL, &w, &[index, four]);
        let va = self.m.emit(op::I_ADD, &w, &[base, offset]);
        let (at, present) = self.device_address(va);
        let three = self.m.constant_u64(3);
        let c0 = self.m.constant_u64(0);
        let low = self.m.emit(op::BITWISE_AND, &w, &[va, three]);
        let aligned = self.m.emit(op::I_EQUAL, &Type::Bool, &[low, c0]);
        let cond = self
            .m
            .emit(op::LOGICAL_AND, &Type::Bool, &[present, aligned]);
        let cond = self.and_active(cond);
        // GZ33r (N2 of GZ33o): the atomic of a fragment program whose
        // tests kill its samples (`frag::plain_writes_tested`), such as
        // GLSL's `imageAtomicAdd` under `early_fragment_tests`, happens
        // only for a sample that passed them so far, and returns 0 where
        // it does not.
        let cond = match self.plain_write_passed() {
            Some(passed) => self.m.emit(op::LOGICAL_AND, &Type::Bool, &[cond, passed]),
            None => cond,
        };
        let ptr = move |t: &mut Self| {
            t.mark_written(va);
            let ty = Type::Pointer(SC_PHYSICAL_STORAGE_BUFFER, Box::new(u32_type()));
            t.m.emit(OP_CONVERT_U_TO_PTR, &ty, &[at])
        };
        self.atomic_at(cond, ptr, SCOPE_DEVICE, opcode, &operands, &dest)
    }

    /// GZ31p (M4): a memory barrier of a fragment shader, the host's
    /// `OpMemoryBarrier` of the device's scope over its memory and images.
    ///
    /// GZ33g (C4 of GZ33d): `memory_barrier`, the first barrier Mesa writes
    /// for any memory barrier of device memory (`agx_compile.c`), is also
    /// an atomic OR of 0 on the zero bytes of the draw's push constants,
    /// with the same semantics. A host may drop a fragment shader's
    /// `OpMemoryBarrier`: lavapipe removes every barrier of a stage that is
    /// not compute (`lvp_pipeline.c`, `remove_barriers`), and its compiler
    /// then moved the loads by address of dEQP's
    /// `memory_model.message_passing` across the guard. An atomic is kept,
    /// and llvmpipe makes it sequentially consistent. The bytes stay zero,
    /// and the atomic is a draw's write, as a store is.
    pub(super) fn memory_barrier(&mut self, op: Op) {
        let scope = self.m.constant_u32(SCOPE_DEVICE);
        let semantics = self.m.constant_u32(MEMORY_BARRIER_SEMANTICS);
        self.m.emit_void(OP_MEMORY_BARRIER, &[scope, semantics]);
        if op != Op::MemoryBarrier {
            return;
        }
        self.iface.stores = true;
        let zero = self.push_word(super::PUSH_ZERO);
        let u = u32_type();
        let ty = Type::Pointer(SC_PHYSICAL_STORAGE_BUFFER, Box::new(u.clone()));
        let ptr = self.m.emit(OP_CONVERT_U_TO_PTR, &ty, &[zero]);
        let fence = self.m.constant_u32(FENCE_SEMANTICS);
        let nothing = self.m.constant_u32(0);
        self.m.emit(OP_ATOMIC_OR, &u, &[ptr, scope, fence, nothing]);
    }

    /// G2051 (card #3484), mark TR: `unknown_barrier_3`, whose meaning is not
    /// known, is the strongest barrier there is here. In a kernel that is
    /// the host's barrier of the device's scope over buffers, images and the
    /// memory of the group, in a fragment shader that of
    /// [`Tx::memory_barrier`] with its atomic.
    pub(super) fn strongest_barrier(&mut self) {
        if self.stage == Stage::Fragment {
            return self.memory_barrier(Op::MemoryBarrier);
        }
        let scope = self.m.constant_u32(SCOPE_DEVICE);
        let semantics = self.m.constant_u32(ALL_MEMORY_SEMANTICS);
        self.m.emit_void(OP_MEMORY_BARRIER, &[scope, semantics]);
    }

    /// [`Tx::barrier`], and over images too.
    pub(super) fn barrier_of_images(&mut self) -> Result<(), String> {
        self.kernel_only("barrier")?;
        let scope = self.m.constant_u32(SCOPE_WORKGROUP);
        let semantics = self.m.constant_u32(ALL_MEMORY_SEMANTICS);
        self.m
            .emit_void(OP_CONTROL_BARRIER, &[scope, scope, semantics]);
        Ok(())
    }

    pub(super) fn barrier(&mut self) -> Result<(), String> {
        self.kernel_only("barrier")?;
        let scope = self.m.constant_u32(SCOPE_WORKGROUP);
        let semantics = self.m.constant_u32(BARRIER_SEMANTICS);
        self.m
            .emit_void(OP_CONTROL_BARRIER, &[scope, scope, semantics]);
        Ok(())
    }
}

#[cfg(test)]
#[path = "memory_tests.rs"]
mod tests;
