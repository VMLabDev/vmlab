//! The run loop of card C1 (DESIGN.md G8f): translate a block, lower it into
//! the pre-decoded block form of `vmlab-hv-tcg-ir` (3d M6, 3e H15), run it,
//! write the registers back, and stop where the core does not go on. M-mode
//! only, on a flat physical address space. The FP helpers of card C3 run as
//! the `Call` operations of a block, and its guards as `Guard`. Card C8
//! replaces this loop with the shared one.
//!
//! Card C2 adds the A extension (G9): an instruction of A ends its block and
//! runs here as one step, `lr` and `sc` on the reservation of the hart and
//! the memory's reservation generations, an AMO as one compare-and-store
//! against the writes of every other hart. The misaligned stores are made
//! as the model makes them (`store`).
//!
//! Sources read: L1 (sail-riscv: the `LOADRES`, `STORECON` and `AMO`
//! clauses of `execute`, `vmem_read_addr`, `vmem_write_addr`, and the
//! reservation of the platform as `oracle.cpp` of the toolchain serves it)
//! and L2 (volume I, "A" Extension for Atomic Instructions).

use crate::decode::{self, Mnemonic};
use crate::lift::{self, Builder, Next, Stop};
use crate::state::State;
use std::collections::HashMap;
use vmlab_hv_tcg::{CodeStamp, Memory};
use vmlab_hv_tcg_ir::block::{self, Code, FIRST_EFFECT, Generic, Lowering, Op, Place};
use vmlab_hv_tcg_ir::native::block::Event;
use vmlab_hv_tcg_ir::native::{Graph, HelperFn, Operation, ScalarId, ScalarType, dce, schedule};

/// The most instructions in one block.
pub const BLOCK_LIMIT: u32 = 64;
const PAGE: u64 = 4096;

/// Why `run` returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    /// The instruction at the PC stops the core. The PC is at it, and it has
    /// not run.
    Stop(Stop),
    /// The budget of instructions is used.
    Budget,
}

/// A fetch at this address that the memory refused. The core of C1 has no
/// trap entry, so the loop returns it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FetchFault(pub u64);

impl std::fmt::Display for FetchFault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "instruction fetch at {:#x} refused", self.0)
    }
}

impl std::error::Error for FetchFault {}

#[derive(Clone, Debug)]
enum LoweredNext {
    Pc(Place),
    Stop {
        pc: u64,
        stop: Stop,
        address: Option<Place>,
    },
}

/// The most arguments of a helper.
const CALL_ARGUMENTS: usize = 8;

/// One pure helper call of a block, at the place of its `Code::Call`.
#[derive(Clone, Debug)]
struct Call {
    function: fn(&[u128]) -> u128,
    args: Vec<Place>,
    result: Place,
    /// The mask of the type of the result.
    mask: u128,
}

impl Call {
    fn run(&self, frame: &mut [u64]) {
        let mut args = [0u128; CALL_ARGUMENTS];
        for (arg, place) in args.iter_mut().zip(&self.args) {
            *arg = place.read(frame);
        }
        let value = (self.function)(&args[..self.args.len()]) & self.mask;
        self.result.write(frame, value);
    }
}

#[derive(Clone, Debug)]
struct LoweredExit {
    /// The register slots that the exit writes (`state::REGISTER_FILE`).
    writes: Vec<(u8, Place)>,
    next: LoweredNext,
    completed: u32,
}

/// One translated block in the block form.
#[derive(Clone, Debug)]
struct Translated {
    frame: Vec<u64>,
    ops: Vec<Op>,
    generics: Vec<Generic>,
    calls: Vec<Call>,
    inputs: Vec<(Place, u8)>,
    exits: Vec<LoweredExit>,
    /// The exit after the last operation.
    last: usize,
    /// The guest code that it was translated from.
    start: u64,
    len: u64,
    stamp: Option<CodeStamp>,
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
    /// The address and the size of the `lr`.
    pub address: u64,
    pub len: usize,
    pub generation: u64,
}

impl Reservation {
    fn set(&self) -> u64 {
        self.address & !(RESERVATION_SET - 1)
    }
}

/// A riscv64 hart of card C1 over the memory `M`.
pub struct Cpu<M> {
    pub state: State,
    pub memory: M,
    /// The reservation of the last `lr`, until an `sc` ends it. A store of
    /// this hart leaves it (`invalidate_on_same_hart_store` false), a write
    /// of another hart into its granules ends it.
    pub reservation: Option<Reservation>,
    blocks: HashMap<(u64, u32), Translated>,
    frame: Vec<u64>,
    /// Blocks translated since the CPU was made.
    pub translations: u64,
    /// The address of the last stop, for `last_stop_address`.
    stop_address: Option<u64>,
}

impl<M: Memory> Cpu<M> {
    pub fn new(memory: M) -> Self {
        Self {
            state: State::default(),
            memory,
            reservation: None,
            blocks: HashMap::new(),
            frame: Vec::new(),
            translations: 0,
            stop_address: None,
        }
    }

    /// Drop every translation.
    pub fn flush(&mut self) {
        self.blocks.clear();
    }

    /// The address of the access of the last `Stop::AccessFault`.
    pub fn last_stop_address(&self) -> Option<u64> {
        self.stop_address
    }

    /// Run at most `budget` instructions.
    pub fn run(&mut self, budget: u64) -> Result<Exit, FetchFault> {
        let mut left = budget;
        while left > 0 {
            // A whole block where the budget allows one, else single steps:
            // two translations of an address at most.
            let limit = if left >= u64::from(BLOCK_LIMIT) {
                BLOCK_LIMIT
            } else {
                1
            };
            let (retired, stop) = self.run_block(limit)?;
            left -= u64::from(retired);
            if let Some(stop) = stop {
                return Ok(Exit::Stop(stop));
            }
        }
        Ok(Exit::Budget)
    }

    /// Run one instruction: `Some` when it stops the core instead.
    pub fn step(&mut self) -> Result<Option<Stop>, FetchFault> {
        Ok(self.run_block(1)?.1)
    }

    fn run_block(&mut self, limit: u32) -> Result<(u32, Option<Stop>), FetchFault> {
        let pc = self.state.pc;
        let valid = self.blocks.get(&(pc, limit)).is_some_and(|block| {
            block.stamp.is_some()
                && block.stamp == self.memory.code_stamp(block.start, block.len as usize)
        });
        if !valid {
            let block = self.translate(pc, limit)?;
            self.blocks.insert((pc, limit), block);
        }
        let block = &self.blocks[&(pc, limit)];
        let frame = &mut self.frame;
        frame.clear();
        frame.extend_from_slice(&block.frame);
        for (place, register) in &block.inputs {
            place.write(frame, u128::from(self.state.slot(usize::from(*register))));
        }
        let mut exit = block.last;
        for op in &block.ops {
            if (op.code as u8) < FIRST_EFFECT {
                // SAFETY: `translate` checked every word and generic index
                // that the operation names against this frame.
                let done = unsafe { block::step_unchecked(op, frame, &block.generics) };
                assert!(
                    done,
                    "an operation of the block outside its domain at {pc:#x}"
                );
                continue;
            }
            match op.code {
                Code::Guard => {
                    if (frame[usize::from(op.a)] != 0) != (op.aux == 1) {
                        exit = op.imm as usize;
                        break;
                    }
                    continue;
                }
                Code::Call => {
                    block.calls[op.imm as usize].run(frame);
                    continue;
                }
                _ => {}
            }
            let address = frame[usize::from(op.a)];
            let bytes = match op.code {
                Code::Load1 | Code::Store1 => 1,
                Code::Load2 | Code::Store2 => 2,
                Code::Load4 | Code::Store4 => 4,
                Code::Load8 | Code::Store8 => 8,
                other => unreachable!("not an effect of this core: {other:?}"),
            };
            let ok = if matches!(
                op.code,
                Code::Load1 | Code::Load2 | Code::Load4 | Code::Load8
            ) {
                let mut buffer = [0u8; 8];
                let ok = self.memory.read(address, &mut buffer[..bytes]).is_ok();
                if ok {
                    frame[usize::from(op.dst)] = u64::from_le_bytes(buffer);
                }
                ok
            } else {
                let value = frame[usize::from(op.b)].to_le_bytes();
                own_write(&mut self.memory, &mut self.reservation, |memory| {
                    store(memory, address, &value[..bytes])
                })
            };
            if !ok {
                exit = op.imm as usize;
                break;
            }
        }
        let exit = &block.exits[exit];
        for (register, place) in &exit.writes {
            self.state
                .set_slot(usize::from(*register), place.read(frame) as u64);
        }
        self.state.retire(u64::from(exit.completed));
        match &exit.next {
            LoweredNext::Pc(place) => {
                self.state.pc = place.read(frame) as u64;
                Ok((exit.completed, None))
            }
            LoweredNext::Stop {
                pc,
                stop: Stop::Atomic(raw),
                ..
            } => {
                self.state.pc = *pc;
                let completed = exit.completed;
                match self.atomic(*raw) {
                    None => Ok((completed + 1, None)),
                    fault => Ok((completed, fault)),
                }
            }
            LoweredNext::Stop { pc, stop, address } => {
                self.state.pc = *pc;
                self.stop_address = address.map(|place| place.read(frame) as u64);
                Ok((exit.completed, Some(*stop)))
            }
        }
    }

    /// Run the instruction of A at the PC, whose bits are `raw`, as one step:
    /// `None` when it retired, else the fault that stops the core at it,
    /// with its address in `last_stop_address`.
    ///
    /// The order of the model: the alignment first (a misaligned `lr`, `sc`
    /// or AMO is an access fault, `misaligned.lrsc` and the `amo` of the
    /// RAM region of `rv64-3b.json`), then the access. An `sc` that does
    /// not match the reservation writes nothing and gives 1, and every `sc`
    /// that retires ends the reservation.
    fn atomic(&mut self, raw: u32) -> Option<Stop> {
        use Mnemonic::*;
        let insn = decode::decode(raw as u16, (raw >> 16) as u16);
        let address = self.state.x[usize::from(insn.rs1)];
        let source = self.state.x[usize::from(insn.rs2)];
        let len: usize = match insn.mnemonic {
            LrW | ScW | AmoswapW | AmoaddW | AmoxorW | AmoandW | AmoorW | AmominW | AmomaxW
            | AmominuW | AmomaxuW => 4,
            _ => 8,
        };
        let load = matches!(insn.mnemonic, LrW | LrD);
        let fault = |cpu: &mut Self| {
            cpu.stop_address = Some(address);
            Some(Stop::AccessFault { store: !load })
        };
        if !address.is_multiple_of(len as u64) {
            return fault(self);
        }
        let result = match insn.mnemonic {
            LrW | LrD => {
                let mut buffer = [0u8; 8];
                let Ok(generation) = self.memory.load_reserved(address, &mut buffer[..len]) else {
                    return fault(self);
                };
                self.reservation = Some(Reservation {
                    address,
                    len,
                    generation,
                });
                extend(u64::from_le_bytes(buffer), len)
            }
            ScW | ScD => {
                let bytes = source.to_le_bytes();
                let held = self
                    .reservation
                    .filter(|held| held.set() == address & !(RESERVATION_SET - 1));
                let stored = match held {
                    None => false,
                    Some(held) => {
                        match self
                            .memory
                            .store_conditional(address, &bytes[..len], held.generation)
                        {
                            Ok(stored) => stored,
                            Err(_) => return fault(self),
                        }
                    }
                };
                self.reservation = None;
                u64::from(!stored)
            }
            m => {
                let Some(old) = own_write(&mut self.memory, &mut self.reservation, |memory| {
                    amo(memory, m, address, source, len)
                }) else {
                    return fault(self);
                };
                extend(old, len)
            }
        };
        if insn.rd != 0 {
            self.state.x[usize::from(insn.rd)] = result;
        }
        self.state.pc = self.state.pc.wrapping_add(u64::from(insn.len));
        self.state.retire(1);
        None
    }

    /// Fetch the instruction at `pc`: its bits and its decoding. `None`
    /// when the memory refuses a byte of it.
    fn fetch(&mut self, pc: u64) -> Option<(u32, decode::Instruction)> {
        let mut low = [0u8; 2];
        self.memory.read(pc, &mut low).ok()?;
        let low = u16::from_le_bytes(low);
        if low & 3 != 3 {
            return Some((u32::from(low), decode::decode(low, 0)));
        }
        let mut high = [0u8; 2];
        self.memory.read(pc.wrapping_add(2), &mut high).ok()?;
        let high = u16::from_le_bytes(high);
        Some((
            u32::from(low) | (u32::from(high) << 16),
            decode::decode(low, high),
        ))
    }

    fn translate(&mut self, entry: u64, limit: u32) -> Result<Translated, FetchFault> {
        self.translations += 1;
        let mut builder = Builder::new(entry);
        let page = entry / PAGE;
        let mut end = entry;
        while !builder.ended {
            let pc = builder.pc;
            if builder.completed == limit || (builder.completed > 0 && pc / PAGE != page) {
                builder.leave(pc);
                break;
            }
            let Some((raw, insn)) = self.fetch(pc) else {
                if builder.completed == 0 {
                    return Err(FetchFault(pc));
                }
                builder.leave(pc);
                break;
            };
            end = end.max(pc + u64::from(insn.len));
            // An instruction that crosses a page is alone in its block (R6).
            let crosses = (pc + u64::from(insn.len) - 1) / PAGE != pc / PAGE;
            if crosses && builder.completed > 0 {
                builder.leave(pc);
                break;
            }
            lift::lift(&mut builder, &insn, raw);
            if !builder.ended {
                builder.completed += 1;
                builder.pc = pc.wrapping_add(u64::from(insn.len));
                if crosses {
                    builder.leave(builder.pc);
                }
            }
        }
        let mut block = builder.block;
        dce::prune_scalars(&mut block);
        let len = end.wrapping_sub(entry).max(2);
        Ok(lower(
            &block,
            entry,
            len,
            self.memory.code_stamp(entry, len as usize),
        ))
    }
}

/// A 32-bit value sign-extended to 64, or a 64-bit one as it is.
fn extend(value: u64, len: usize) -> u64 {
    if len == 4 {
        value as u32 as i32 as i64 as u64
    } else {
        value
    }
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
    let intact = memory.reservation_generation(held.address, held.len) == held.generation;
    let result = write(memory);
    if intact {
        *reservation = Some(Reservation {
            generation: memory.reservation_generation(held.address, held.len),
            ..held
        });
    }
    result
}

/// The bytes of a misaligned access that the model of `rv64-3b.json` makes
/// as one access: 16, its `misaligned_atomicity_granule_size_exp` of 4.
const GRANULE: u64 = 16;

/// Store `value` at `address` as the Sail model does: an aligned store, or a
/// misaligned one inside one granule, is one write. A misaligned store that
/// crosses a granule is made of aligned pieces of the size that the address
/// is aligned to, in increasing order (`order_decreasing` false), each its
/// own physical write. `false` when the memory refuses a piece.
fn store<M: Memory>(memory: &mut M, address: u64, value: &[u8]) -> bool {
    let len = value.len() as u64;
    let crosses = address / GRANULE != (address + len - 1) / GRANULE;
    if address.is_multiple_of(len) || !crosses {
        return memory.write(address, value).is_ok();
    }
    let piece = 1usize << address.trailing_zeros().min(len.trailing_zeros());
    value
        .chunks(piece)
        .enumerate()
        .all(|(i, part)| memory.write(address + (i * piece) as u64, part).is_ok())
}

fn lower(
    block: &vmlab_hv_tcg_ir::native::block::BlockOf<lift::RvExit>,
    start: u64,
    len: u64,
    stamp: Option<CodeStamp>,
) -> Translated {
    let graph = &block.graph;
    let mut lowering = Lowering::new(graph).expect("a block of C1 fits the frame");
    let mut seen = vec![false; graph.scalars.len()];
    let mut inputs = Vec::new();
    let mut calls = Vec::new();
    let mut roots = Vec::new();
    let mut last = None;
    for event in &block.events {
        roots.clear();
        match event {
            Event::Guard {
                condition, exit, ..
            } => {
                roots.push(*condition);
                exit_roots(&block.exits[*exit], &mut roots);
            }
            Event::ReadMemory { address, error, .. } => {
                roots.push(*address);
                exit_roots(&block.exits[*error], &mut roots);
            }
            Event::WriteMemory {
                address,
                value,
                error,
                ..
            } => {
                roots.extend([*address, *value]);
                exit_roots(&block.exits[*error], &mut roots);
            }
            Event::Exit(exit) => exit_roots(&block.exits[*exit], &mut roots),
            other => unreachable!("an event that the lifters do not make: {other:?}"),
        }
        emit(
            graph,
            &mut lowering,
            &mut seen,
            &mut inputs,
            &mut calls,
            &roots,
        );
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
            Event::Exit(exit) => {
                last = Some(*exit);
                break;
            }
            _ => unreachable!(),
        }
    }
    let exits = block
        .exits
        .iter()
        .map(|exit| LoweredExit {
            writes: exit
                .writeback
                .writes
                .iter()
                .map(|(slot, scalar)| (*slot as u8, lowering.place(*scalar)))
                .collect(),
            next: match &exit.next {
                Next::Pc(scalar) => LoweredNext::Pc(lowering.place(*scalar)),
                Next::Stop { pc, stop, address } => LoweredNext::Stop {
                    pc: *pc,
                    stop: *stop,
                    address: address.map(|scalar| lowering.place(scalar)),
                },
            },
            completed: exit.completed,
        })
        .collect();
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
        |call: &Call| call.args.iter().copied().all(in_frame) && in_frame(call.result);
    assert!(
        calls.iter().all(in_frame_call),
        "a helper call outside its frame"
    );
    Translated {
        frame: lowering.frame,
        ops: lowering.ops,
        generics: lowering.generics,
        calls,
        inputs,
        exits,
        last: last.expect("a block ends with an exit"),
        start,
        len,
        stamp,
    }
}

fn exit_roots(exit: &lift::RvExit, roots: &mut Vec<ScalarId>) {
    roots.extend(exit.writeback.writes.iter().map(|(_, scalar)| *scalar));
    match &exit.next {
        Next::Pc(scalar) => roots.push(*scalar),
        Next::Stop { address, .. } => roots.extend(*address),
    }
}

fn emit(
    graph: &Graph,
    lowering: &mut Lowering,
    seen: &mut [bool],
    inputs: &mut Vec<(Place, u8)>,
    calls: &mut Vec<Call>,
    roots: &[ScalarId],
) {
    for id in schedule::scalars(graph, roots, seen) {
        match &graph.scalars[id].operation {
            Operation::Constant(value) => lowering.constant(id, *value),
            Operation::Input(register) => inputs.push((lowering.place(id), *register as u8)),
            Operation::Effect(_) => {}
            // A pure helper runs at its place among the operations.
            Operation::Call { helper, args } => {
                let HelperFn::Pure(function) = helper.0.function else {
                    unreachable!("the lifters call pure helpers only");
                };
                assert!(
                    args.len() <= CALL_ARGUMENTS,
                    "a helper with too many arguments"
                );
                let mask = match graph.scalars[id].ty {
                    ScalarType::Bits(width) if width < 128 => (1u128 << width) - 1,
                    ScalarType::Bool => 1,
                    _ => u128::MAX,
                };
                lowering.effect(Code::Call, 0, 0, 0, 0, calls.len() as u64);
                calls.push(Call {
                    function,
                    args: args.iter().map(|arg| lowering.place(*arg)).collect(),
                    result: lowering.place(id),
                    mask,
                });
            }
            _ => lowering.scalar(graph, id),
        }
    }
}
