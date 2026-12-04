//! The builder that the lifters share (DESIGN.md G3): the register slots of
//! one block (the integer and FP registers, `fcsr` and `mstatus`) as scalars
//! of a `native::Graph`, its guards, its helper calls and its exits.
//!
//! Sources read: none. This file holds no instruction semantics.

use crate::state::Privilege;
use crate::state::{F0, FCSR_SLOT, MSTATUS_SLOT, PC_SLOT, REGISTER_FILE, SLOTS};
use vmlab_hv_tcg_ir::native::block::{BlockOf, Event, ExitId, ExitScalars};
use vmlab_hv_tcg_ir::native::regfile::Writeback;
use vmlab_hv_tcg_ir::native::{Binary, Helper, HelperRef, ScalarId, ScalarType, Unary};

const B64: ScalarType = ScalarType::Bits(64);

/// Why a block leaves to the loop instead of to the next PC: what the core
/// does not run in the graph (G3d). The loop takes the trap of `Ecall`,
/// `Ebreak`, `Illegal` and `AccessFault`, and runs `System`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    Ecall,
    Ebreak,
    /// An encoding outside G2 (G3e), with its bits: 16 or 32 of them. Also
    /// an FP instruction while FS is Off, and one whose dynamic rounding
    /// mode is `frm` with a reserved value, which the model makes an
    /// Illegal Instruction too.
    Illegal(u32),
    /// A CSR access that the block does not make itself (`lift`), `mret`,
    /// `sret`, `wfi` or `sfence.vma`, with its bits: the loop runs it as
    /// one step in Rust (cards C4 and C10, phase 3c C2).
    System(u32),
    /// A load, a store or an instruction of A that the translation, PMP or
    /// the memory refused. The loop holds the exception, with its `xtval`.
    AccessFault {
        store: bool,
    },
}

/// Where a block goes when it leaves through an exit. No block holds its
/// own virtual address (phase 3c H3a): one translation serves its physical
/// code at every virtual address that maps it, so every PC that the block
/// knows is a distance from the PC at its entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Next {
    /// The next PC, computed from the registers (`jalr`).
    Pc(ScalarId),
    /// The next PC as its distance from the entry of the block: a constant,
    /// or a select of two (a conditional branch).
    Relative(ScalarId),
    /// The instruction `distance` bytes from the entry of the block is not
    /// run, and the loop stops there. A fault carries the address in
    /// `address`.
    Stop {
        distance: u64,
        stop: Stop,
        address: Option<ScalarId>,
    },
}

/// The exit payload of a riscv64 block (3d R8): the registers that it writes
/// back, where it goes, and how many of its instructions are complete.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RvExit {
    pub writeback: Writeback,
    pub next: Next,
    pub completed: u32,
}

impl ExitScalars for RvExit {
    fn for_each_scalar(&mut self, visit: &mut dyn FnMut(&mut ScalarId)) {
        self.writeback.for_each_scalar(visit);
        match &mut self.next {
            Next::Pc(scalar) | Next::Relative(scalar) => visit(scalar),
            Next::Stop { address, .. } => {
                if let Some(address) = address {
                    visit(address);
                }
            }
        }
    }
}

pub struct Builder {
    pub block: BlockOf<RvExit>,
    /// The value of each register slot now. `None`: not read and not
    /// written.
    current: [Option<ScalarId>; SLOTS],
    written: [bool; SLOTS],
    /// The address of the instruction that is being lifted, as the loop
    /// asked for the block: only its distance from `entry` goes into the
    /// block (H3a).
    pub pc: u64,
    /// The address of the first instruction of the block.
    entry: u64,
    /// The input of the PC at the entry, once read.
    entry_pc: Option<ScalarId>,
    /// Its length in bytes.
    pub len: u8,
    /// The instructions before it that are complete.
    pub completed: u32,
    /// Set when the instruction ends the block.
    pub ended: bool,
    /// Set once the block has checked that FS is not Off: nothing inside a
    /// block can turn it off, because a CSR access to `mstatus` ends one.
    pub fp_checked: bool,
    /// The address of the clock of the hart when the context of the block
    /// lets it read `time` (`Lines::clock_address`, G7c): the read is then
    /// a helper call and does not end the block. `None`: it ends the block
    /// as every other CSR access does.
    pub time: Option<u64>,
    /// The privilege of the context of the block, which the CSR reads
    /// inside it are checked against (phase 3c C2, H1c).
    pub privilege: Privilege,
    effects: usize,
    /// The lists of the writes of the exits of earlier blocks, empty, for
    /// the exits of this one (phase 3c C6, DESIGN.md H5a).
    spare: Spare,
}

/// The lists of the writes of the exits of a block, kept by the hart for
/// the exits of the next one (phase 3c C6, DESIGN.md H5a, as 3e DESIGN.md
/// J11 for aarch64): once they have grown, an exit takes no heap call.
#[derive(Default)]
pub struct Spare {
    writes: Vec<Vec<(usize, ScalarId)>>,
}

impl Spare {
    /// Take the lists of the exits of `block`, which leaves it without
    /// exits.
    pub fn keep(&mut self, block: &mut BlockOf<RvExit>) {
        for exit in block.exits.drain(..) {
            let mut writes = exit.writeback.writes;
            writes.clear();
            self.writes.push(writes);
        }
    }
}

impl Builder {
    pub fn new(entry: u64) -> Self {
        Self::with_block(BlockOf::default(), Spare::default(), entry)
    }

    /// A builder that fills `block`, which is empty: the block of an earlier
    /// translation, cleared, whose lists keep their memory, and that takes
    /// the lists of the writes of its exits from `spare` (phase 3c C6).
    pub fn with_block(block: BlockOf<RvExit>, spare: Spare, entry: u64) -> Self {
        debug_assert!(block.events.is_empty() && block.graph.scalars.is_empty());
        Self {
            block,
            current: [None; SLOTS],
            written: [false; SLOTS],
            pc: entry,
            entry,
            entry_pc: None,
            len: 4,
            completed: 0,
            ended: false,
            fp_checked: false,
            time: None,
            privilege: Privilege::Machine,
            effects: 0,
            spare,
        }
    }

    /// The block that was built, and the spare lists for the next one.
    pub fn finish(self) -> (BlockOf<RvExit>, Spare) {
        (self.block, self.spare)
    }

    /// The value of the register slot `slot`.
    fn slot(&mut self, slot: usize) -> ScalarId {
        if let Some(value) = self.current[slot] {
            return value;
        }
        let value = REGISTER_FILE.read(&mut self.block.graph, slot);
        self.current[slot] = Some(value);
        value
    }

    fn set_slot(&mut self, slot: usize, value: ScalarId) {
        self.current[slot] = Some(value);
        self.written[slot] = true;
    }

    /// The address `va` of the code of the block, as the block computes it:
    /// the PC at its entry plus the distance (H3a).
    pub fn code_address(&mut self, va: u64) -> ScalarId {
        let entry = match self.entry_pc {
            Some(entry) => entry,
            None => {
                let entry = REGISTER_FILE.read(&mut self.block.graph, PC_SLOT);
                self.entry_pc = Some(entry);
                entry
            }
        };
        let distance = va.wrapping_sub(self.entry);
        if distance == 0 {
            return entry;
        }
        let distance = self.constant(distance);
        self.bin(Binary::Add, entry, distance)
    }

    /// The distance from the entry of the block to the address `delta`
    /// bytes from the instruction that is being lifted, as a constant: a
    /// next PC of `Next::Relative`.
    pub fn distance(&mut self, delta: u64) -> ScalarId {
        self.constant(self.pc.wrapping_add(delta).wrapping_sub(self.entry))
    }

    /// The value of `xn`. `x0` is the constant zero (G3b).
    pub fn x(&mut self, n: u8) -> ScalarId {
        if n == 0 {
            return self.constant(0);
        }
        self.slot(usize::from(n))
    }

    /// Write `xn`. A write of `x0` is dropped.
    pub fn set_x(&mut self, n: u8, value: ScalarId) {
        if n != 0 {
            self.set_slot(usize::from(n), value);
        }
    }

    /// The raw 64 bits of `fn`.
    pub fn f(&mut self, n: u8) -> ScalarId {
        self.slot(F0 + usize::from(n))
    }

    /// Write the raw 64 bits of `fn`.
    pub fn set_f(&mut self, n: u8, value: ScalarId) {
        self.set_slot(F0 + usize::from(n), value);
    }

    pub fn fcsr(&mut self) -> ScalarId {
        self.slot(FCSR_SLOT)
    }

    pub fn set_fcsr(&mut self, value: ScalarId) {
        self.set_slot(FCSR_SLOT, value);
    }

    pub fn mstatus(&mut self) -> ScalarId {
        self.slot(MSTATUS_SLOT)
    }

    pub fn set_mstatus(&mut self, value: ScalarId) {
        self.set_slot(MSTATUS_SLOT, value);
    }

    /// Stop the block at this instruction with `stop` unless the Bool
    /// `condition` holds.
    pub fn guard(&mut self, condition: ScalarId, stop: Stop) {
        let exit = self.stop_exit(stop, None);
        self.block.events.push(Event::Guard {
            condition,
            expected: true,
            exit,
        });
    }

    /// The result, of the type `ty`, of the pure helper `helper` on `args`.
    pub fn call(&mut self, ty: ScalarType, helper: &'static Helper, args: &[ScalarId]) -> ScalarId {
        self.block
            .graph
            .call(ty, helper, args)
            .expect("a pure helper with its count of arguments")
    }

    pub fn constant(&mut self, value: u64) -> ScalarId {
        self.block.graph.constant(B64, u128::from(value))
    }

    pub fn bool_constant(&mut self, value: bool) -> ScalarId {
        self.block
            .graph
            .constant(ScalarType::Bool, u128::from(value))
    }

    /// A 64-bit binary operation.
    pub fn bin(&mut self, op: Binary, a: ScalarId, b: ScalarId) -> ScalarId {
        self.block
            .graph
            .binary(B64, op, a, b)
            .expect("64-bit binary operation")
    }

    /// A binary operation of the type `ty`.
    pub fn bin_ty(&mut self, ty: ScalarType, op: Binary, a: ScalarId, b: ScalarId) -> ScalarId {
        self.block
            .graph
            .binary(ty, op, a, b)
            .expect("binary operation")
    }

    /// A comparison: a Bool.
    pub fn compare(&mut self, op: Binary, a: ScalarId, b: ScalarId) -> ScalarId {
        self.block
            .graph
            .binary(ScalarType::Bool, op, a, b)
            .expect("comparison")
    }

    /// `a < b` as signed 64-bit numbers: the graph's comparisons of
    /// bitvectors are unsigned, so both sides have their sign bit flipped.
    pub fn less_signed(&mut self, a: ScalarId, b: ScalarId) -> ScalarId {
        let sign = self.constant(1 << 63);
        let a = self.bin(Binary::Xor, a, sign);
        let b = self.bin(Binary::Xor, b, sign);
        self.compare(Binary::LessUnsigned, a, b)
    }

    pub fn unary(&mut self, op: Unary, value: ScalarId) -> ScalarId {
        self.block
            .graph
            .unary(B64, op, value)
            .expect("64-bit unary operation")
    }

    pub fn unary_ty(&mut self, ty: ScalarType, op: Unary, value: ScalarId) -> ScalarId {
        self.block
            .graph
            .unary(ty, op, value)
            .expect("unary operation")
    }

    /// The low 32 bits of `value`, sign-extended to 64.
    pub fn sext32(&mut self, value: ScalarId) -> ScalarId {
        self.unary(Unary::SignExtend(32), value)
    }

    /// The low 32 bits of `value`, zero-extended to 64.
    pub fn zext32(&mut self, value: ScalarId) -> ScalarId {
        let mask = self.constant(0xffff_ffff);
        self.bin(Binary::And, value, mask)
    }

    /// A 64-bit `when_true` where the Bool `condition` holds, else
    /// `when_false`.
    pub fn select(
        &mut self,
        condition: ScalarId,
        when_true: ScalarId,
        when_false: ScalarId,
    ) -> ScalarId {
        self.block
            .graph
            .select(B64, condition, when_true, when_false)
            .expect("64-bit select")
    }

    /// A Bool as the 64-bit 0 or 1.
    pub fn from_bool(&mut self, condition: ScalarId) -> ScalarId {
        let one = self.constant(1);
        let zero = self.constant(0);
        self.select(condition, one, zero)
    }

    /// The registers that the block has written so far, for an exit.
    pub fn writeback(&mut self) -> Writeback {
        let mut writes = self.spare.writes.pop().unwrap_or_default();
        writes.extend(
            (1..SLOTS)
                .filter(|n| self.written[*n])
                .map(|n| (n, self.current[n].expect("written register"))),
        );
        Writeback { writes }
    }

    /// An exit that stops at the instruction that is being lifted, with the
    /// registers as they are before it.
    pub fn stop_exit(&mut self, stop: Stop, address: Option<ScalarId>) -> ExitId {
        let exit = RvExit {
            writeback: self.writeback(),
            next: Next::Stop {
                distance: self.pc.wrapping_sub(self.entry),
                stop,
                address,
            },
            completed: self.completed,
        };
        self.block.exit(exit)
    }

    /// End the block at this instruction, which is not run.
    pub fn stop(&mut self, stop: Stop) {
        let exit = self.stop_exit(stop, None);
        self.block.events.push(Event::Exit(exit));
        self.ended = true;
    }

    /// End the block after this instruction, at the PC `next`.
    pub fn jump(&mut self, next: ScalarId) {
        self.end(Next::Pc(next), self.completed + 1);
    }

    /// End the block after this instruction, at the PC `distance` bytes
    /// from the entry of the block (`distance`).
    pub fn jump_relative(&mut self, distance: ScalarId) {
        self.end(Next::Relative(distance), self.completed + 1);
    }

    /// End the block after this instruction, at the next instruction.
    pub fn jump_next(&mut self) {
        let next = self.fall_through();
        self.jump_relative(next);
    }

    /// End the block before the instruction at `pc`, which is the next PC.
    pub fn leave(&mut self, pc: u64) {
        let next = self.constant(pc.wrapping_sub(self.entry));
        self.end(Next::Relative(next), self.completed);
    }

    fn end(&mut self, next: Next, completed: u32) {
        let exit = RvExit {
            writeback: self.writeback(),
            next,
            completed,
        };
        let exit = self.block.exit(exit);
        self.block.events.push(Event::Exit(exit));
        self.ended = true;
    }

    /// The distance from the entry of the block to the next instruction.
    pub fn fall_through(&mut self) -> ScalarId {
        self.distance(u64::from(self.len))
    }

    /// The address of the next instruction, as a register value: the link
    /// of `jal` and `jalr`.
    pub fn link(&mut self) -> ScalarId {
        self.code_address(self.pc.wrapping_add(u64::from(self.len)))
    }

    /// A load of `bytes` bytes at `address`: its zero-extended value. A
    /// refused access stops the block at this instruction.
    pub fn load(&mut self, address: ScalarId, bytes: u8) -> ScalarId {
        let error = self.stop_exit(Stop::AccessFault { store: false }, Some(address));
        let result = self
            .block
            .graph
            .effect(self.effects, ScalarType::Bits(u16::from(bytes) * 8));
        self.effects += 1;
        self.block.events.push(Event::ReadMemory {
            address,
            bytes,
            exclusive: false,
            result,
            error,
        });
        result
    }

    /// A store of the low `bytes` bytes of `value` at `address`.
    pub fn store(&mut self, address: ScalarId, value: ScalarId, bytes: u8) {
        let error = self.stop_exit(Stop::AccessFault { store: true }, Some(address));
        let value = self.block.graph.slice(value, 0, u16::from(bytes) * 8);
        self.block.events.push(Event::WriteMemory {
            address,
            value,
            bytes,
            exclusive: false,
            result: None,
            error,
            invalidated: error,
        });
    }

    /// The instruction of A that `op` names (`atomic::MNEMONICS`), of
    /// `bytes` bytes at the address `address` with the operand `source`, as
    /// one effect of the block (phase 3c C2, H1a): the value that `rd`
    /// gets. A refused access, or a misaligned one, stops the block at this
    /// instruction with the exception that the effect gives.
    pub fn atomic(
        &mut self,
        address: ScalarId,
        source: ScalarId,
        bytes: u8,
        op: u8,
        store: bool,
    ) -> ScalarId {
        let error = self.stop_exit(Stop::AccessFault { store }, Some(address));
        let result = self.block.graph.effect(self.effects, B64);
        self.effects += 1;
        self.block.events.push(Event::AtomicMemory {
            address,
            operands: [source, source],
            bytes,
            op,
            result,
            error,
            invalidated: error,
        });
        result
    }

    /// The ordered helper `helper` on `args`, at its place among the
    /// events: its 64-bit result when it has one.
    pub fn ordered(&mut self, helper: &'static Helper, args: &[ScalarId]) -> Option<ScalarId> {
        let results: Vec<ScalarId> = (0..helper.results)
            .map(|_| {
                let result = self.block.graph.effect(self.effects, B64);
                self.effects += 1;
                result
            })
            .collect();
        let first = results.first().copied();
        self.block.events.push(Event::Call {
            helper: HelperRef(helper),
            args: args.to_vec(),
            results,
        });
        first
    }
}
