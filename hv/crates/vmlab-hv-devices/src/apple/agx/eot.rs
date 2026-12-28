//! The generic end-of-tile program run as a program (card #2897, GPU YC7,
//! stop G15b of `hv/docs/plans/phase-macos-m1/MS7-REPORT.md`).
//!
//! Apple's driver first gives a process an end-of-tile program that does
//! not name its stores by constants: it loads each target's tile offset and
//! texture state slot from memory, in a loop over the targets, and stores
//! through a texture slot held in a register. [`background::tile_stores`]
//! reads only stores whose offset is a constant loaded before them, so it
//! refuses that program. Here the program is run for one thread, as the
//! chip runs it: its registers, its uniforms as the job's uniform words
//! fill them, the loads from the guest memory they address, and its control
//! flow, and each `imgwblk` it reaches is a store with the offset and the
//! slot that its registers hold there.
//!
//! What a value is, is what the translation of `vmlab-hv-agx` computes for
//! the instruction (`translate/alu.rs`, `translate/flow.rs`,
//! `translate/vertex.rs`'s `load`): the semantics of the applegpu
//! documentation (Dougall Johnson, `docs.html`) and of Mesa's `AGX2.xml`,
//! read for facts under D3. Nothing else is assumed:
//!
//! - A value the thread cannot know before it runs (a special register, a
//!   sample, a float result, a register the part never wrote, a uniform
//!   half no word fills) is unknown. It may flow into registers that no
//!   store or branch reads; a store or a branch that reads one is refused
//!   by name.
//! - An instruction that writes anything but registers (memory, the tile,
//!   an image, a state slot, a uniform outside the preamble) or jumps
//!   other than `jmp_any` and `jmp_none` is refused by name (GD8, YS3).
//! - The control flow is the execution mask stack of one thread: `r0l`
//!   counts the pops that make it active again, `if`, `else`, `while` and
//!   `pop_exec` change it, `jmp_any` jumps while the thread is active and
//!   `jmp_none` while it is not, and `stop` ends the part.
//! - A run longer than [`MAX_STEPS`] instructions is refused.
//!
//! The preamble runs first, once; the main program then starts with no
//! register of the preamble (reviewer note F1 of #1845) and with the
//! uniforms the preamble stored.
//!
//! [`background::tile_stores`]: super::background::tile_stores

use std::collections::HashMap;

use vmlab_hv_agx::isa::{self, Instr, Kind, Op, Operand};
use vmlab_hv_agx::program::Program;

use super::target::TileStore;

/// The most instructions one run takes: the generic program of G15b is
/// about 2,000 instructions and loops once a render target, at most 8.
pub const MAX_STEPS: usize = 1 << 18;

/// A counter `r0l` of a run of a dispatch that the run does not know.
const UNKNOWN: u16 = u16::MAX;

/// The register file: 256 halves (r0l to r127h).
const REG_HALVES: usize = 256;

/// Where a value the thread cannot know came from, for a refusal: an
/// instruction the run does not compute (a special register with its code),
/// a uniform half no word fills, or a register the part never wrote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Origin {
    Op(Op, usize, Option<u32>),
    Uniform(u16),
    Unwritten(u16),
}

impl Origin {
    fn describe(self) -> String {
        match self {
            Origin::Op(Op::Mfsr, at, sr) => format!(
                "the special register {} read at +{at:#x}",
                sr.and_then(|v| isa::enum_name(isa::SR, v))
                    .map_or_else(|| format!("{sr:?}"), str::to_string)
            ),
            Origin::Op(op, at, _) => format!("{} at +{at:#x}", op.name()),
            Origin::Uniform(h) => format!("uniform half {h}, which no uniform word fills"),
            Origin::Unwritten(h) => format!("register half {h}, which nothing of the part wrote"),
        }
    }
}

/// What a run did, for the log of the renderer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Run {
    /// The stores, in the order the program reached them, each once.
    pub stores: Vec<TileStore>,
    /// The instructions run.
    pub steps: usize,
    /// The `load`s run.
    pub loads: usize,
    /// The `imgwblk`s reached, a repeat of the same store included.
    pub reached: usize,
}

/// Read `buf.len()` bytes of the job's context at a GPU address.
pub type Read<'a> = dyn FnMut(u64, &mut [u8]) -> Result<(), String> + 'a;

/// Run `program` for one thread and give the stores it reaches. `uniforms`
/// holds the halves the uniform words fill ([`super::background::uniform_halves`]),
/// `read` the job's memory.
pub fn run(
    program: &Program,
    uniforms: &HashMap<u16, u16>,
    read: &mut Read,
) -> Result<Run, String> {
    let mut m = Machine::new(uniforms, read);
    if let Some(code) = &program.preamble {
        m.part(code, "preamble")?;
    }
    m.part(&program.main, "main")?;
    Ok(m.out)
}

/// The uniform halves that the main part of `program` starts with (G2558, card
/// #3640): those of `uniforms`, and those that the preamble stores, `None` for
/// one that the run cannot know.
pub fn after_preamble(
    program: &Program,
    uniforms: &HashMap<u16, u16>,
    read: &mut Read,
) -> Result<HashMap<u16, Option<u16>>, String> {
    let mut m = Machine::new(uniforms, read);
    if let Some(code) = &program.preamble {
        // A state store writes neither a register nor a uniform.
        let state = |i: &&Instr| !matches!(i.op, Op::TexStateStore | Op::SamplerStateStore);
        let code: Vec<Instr> = code.iter().filter(state).cloned().collect();
        m.part_dispatch(&code, "preamble", Loads::Kept)?;
    }
    Ok(m.uniforms)
}

/// How a run of a dispatch gives back a `load` whose values it knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Loads {
    /// As `ldimm`s of the values: a background program, whose translation
    /// reads no guest memory by address.
    Values,
    /// As the `load` itself: a draw's fragment shader (G40), whose
    /// translation reads memory by address.
    Kept,
}

/// What a run of a dispatch did ([`dispatch`]), for the log of the renderer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dispatch {
    /// The instructions of both parts as read, and as given back.
    pub read: usize,
    pub kept: usize,
    /// The bytes of the main part as read, and as given back.
    pub read_bytes: usize,
    pub kept_bytes: usize,
    /// The instructions run, and the `load`s among them.
    pub steps: usize,
    pub loads: usize,
    /// The first condition the run could not know, where one was met:
    /// from there each thread may take either way.
    pub unknown: Option<String>,
    /// The passes of a `load` given as the values it loaded, and of a
    /// sample given the texture state slot its register held.
    pub loads_known: usize,
    pub textures_known: usize,
}

/// G26 of card #2903 (GPU YC8, Q6 = O2 of the operator, card #2906): the
/// generic background program that Apple's driver gives the first pass of
/// a process is a dispatch over cases, longer than the model translates.
/// Here it is run for one thread on the job's uniforms and memory, as
/// [`run`] runs the generic end-of-tile program, and the program given back
/// is what the run went through, in its order: the case the dispatch
/// reaches, with the same effect for every thread.
///
/// The run follows the control flow of every thread at once: each state a
/// thread may be in, its counter `r0l` and its execution flag. A condition
/// on values the run knows (immediates, uniforms, loads from addresses it
/// knows, what it computes of them) is the same for every thread; a
/// condition on any other value (a sample, a special register) may go
/// either way, and both outcomes are kept. The program given back holds:
///
/// - each control flow instruction the run passes (`if`, `else`, `while`,
///   `pop_exec`, `update_exec`), as it counts for every thread;
/// - each other instruction the run passes where some thread may be
///   active; one it passes where none can be writes nothing;
/// - no jump: a forward `jmp_none` that the run takes, where no thread can
///   be active, skips code for every thread, and one it does not take
///   changes nothing; a backward `jmp_any` that closes a loop is taken
///   exactly where every thread is active and not taken where none is, so
///   the loop's passes follow one another as the run made them (the loop
///   is unrolled). A `jmp_any` where the run cannot tell whether a thread
///   is active is refused by name, as is every write the run refuses
///   ([`refused`]) but the tile's, the sample mask's and the depth's, which
///   no instruction of the program reads back, and the stack's, which the
///   run follows (G2066);
/// - the `stop` that ends it.
///
/// With [`Loads::Values`], a `load` whose values the run knew on that pass
/// is given as `ldimm`s of those values; and a sample whose texture state slot a register held as
/// that slot: the translation of a background program reads no guest
/// memory by address and no texture from a register (the YC9 runs m4 and
/// m6 of card #2906, where the loads of a loop differ from pass to pass).
/// A sample that takes its texture from a heap names a descriptor in
/// memory by that register and not a slot, so it is given as it is.
///
/// The run reads past [`MAX_CODE`](super::background::MAX_CODE) for this
/// purpose only; the program given back must fit in it.
pub fn dispatch(
    program: &Program,
    uniforms: &HashMap<u16, u16>,
    loads: Loads,
    read: &mut Read,
) -> Result<(Program, Dispatch), String> {
    let mut m = Machine::new(uniforms, read);
    let preamble = match &program.preamble {
        Some(code) => Some(m.part_dispatch(code, "preamble", loads)?),
        None => None,
    };
    let main = m.part_dispatch(&program.main, "main", loads)?;
    let bytes = |code: &[Instr]| code.last().map_or(0, |i| i.offset + i.len());
    let parts = |p: &Option<Vec<Instr>>, m: &Vec<Instr>| p.as_ref().map_or(0, Vec::len) + m.len();
    let out = Dispatch {
        read: parts(&program.preamble, &program.main),
        kept: parts(&preamble, &main),
        read_bytes: bytes(&program.main),
        kept_bytes: bytes(&main),
        steps: m.out.steps,
        loads: m.out.loads,
        unknown: m.unknown_flow,
        loads_known: m.loads_known,
        textures_known: m.textures_known,
    };
    Ok((Program { preamble, main }, out))
}

/// `ldimm` of a 16-bit value into register half `half`: the 4-byte
/// `ldimm16` of `vmlab_hv_agx::isa`'s table (`0x62`, `0x00`, the value),
/// its destination then set to the half.
fn ldimm16(half: u16, value: u16) -> Result<Instr, String> {
    let [lo, hi] = value.to_le_bytes();
    let mut ins = isa::decode_one(&[0x62, 0x00, lo, hi], 0).map_err(|e| e.to_string())?;
    if ins.op != Op::Ldimm16 || ins.dests.len() != 1 || ins.dests[0].size != 16 {
        return Err("the table's ldimm16 is not of the form written".into());
    }
    ins.dests[0].value = i64::from(half);
    Ok(ins)
}

/// The register half that holds the samples and the tile offset of an
/// `st_tile` with bit 23 set, or none for a store without the bit (G473, card
/// #3028, mark TR). Apple's background programs of several targets store so:
/// the samples field, which then names a register although its own register
/// bit is clear, is a half whose low byte is the mask of the samples and
/// whose high byte is the tile offset. Seen in the guest: the offset byte is
/// that of the pass's second target in two passes of different formats, and
/// a clear of 4 samples stores in a loop, one bit of the mask at a time.
pub fn tile_store_register(ins: &Instr) -> Option<Operand> {
    let bit23 = ins.bytes.get(2).is_some_and(|b| b & 0x80 != 0);
    let samples = ins.srcs.get(2)?;
    (ins.op == Op::StTile && bit23 && samples.kind == Kind::Imm).then_some(Operand {
        kind: Kind::Reg,
        size: 16,
        ..*samples
    })
}

struct Machine<'r, 'a> {
    uniforms: HashMap<u16, Option<u16>>,
    regs: [Option<u16>; REG_HALVES],
    /// The instruction that last wrote each half, for a refusal.
    writers: [Option<(Op, usize)>; REG_HALVES],
    /// Where each half that is not known came from.
    origins: [Option<Origin>; REG_HALVES],
    /// The instruction that runs, and where a value it cannot compute
    /// comes from.
    at: (Op, usize),
    cause: Option<Origin>,
    read: &'r mut Read<'a>,
    out: Run,
    /// In a run of a dispatch, each state a thread may be in: its counter
    /// `r0l` ([`UNKNOWN`] where an instruction wrote it with a value the
    /// run does not know) and its execution flag, sorted. The flag is
    /// recomputed only by the control flow instructions (`translate/flow.rs`):
    /// another instruction that writes `r0l` changes the counter alone, as
    /// a program with no control flow uses `r0` as any register (G26 of the
    /// YC9 run m3: the generic background program's preamble loads into it).
    exec: Vec<(u16, bool)>,
    /// The first control flow instruction whose condition the run of a
    /// dispatch could not know, for a refusal.
    unknown_flow: Option<String>,
    /// Each uniform half the preamble stored with no value the run knows:
    /// where, and where the register's value came from (none where not
    /// every thread ran the store), for a refusal.
    stored: HashMap<u16, (usize, Option<Origin>)>,
    /// G2066 (card #3484): the halves of the stack that the run of a dispatch
    /// saw written, by the half of the offset: the value, or where one that it
    /// does not know came from.
    stack: HashMap<u32, Result<u16, Origin>>,
    /// The last write that could be at any place of the stack. What is not in
    /// `stack` came from there.
    stack_lost: Option<Origin>,
    /// What the `load` the run of a dispatch just ran loaded, where the
    /// run knew all of it.
    last_load: Option<Vec<(u16, u16)>>,
    /// The `load`s and the texture registers the run of a dispatch gave as
    /// values.
    loads_known: usize,
    textures_known: usize,
}

/// A failure of one instruction, to be named with where it is.
type Step<T> = Result<T, String>;

impl<'r, 'a> Machine<'r, 'a> {
    /// A thread before its first part, its uniforms those of `uniforms`.
    fn new(uniforms: &HashMap<u16, u16>, read: &'r mut Read<'a>) -> Self {
        Machine {
            uniforms: uniforms.iter().map(|(h, v)| (*h, Some(*v))).collect(),
            regs: [None; REG_HALVES],
            writers: [None; REG_HALVES],
            origins: [None; REG_HALVES],
            at: (Op::Stop, 0),
            cause: None,
            read,
            out: Run::default(),
            exec: Vec::new(),
            unknown_flow: None,
            stored: HashMap::new(),
            stack: HashMap::new(),
            stack_lost: None,
            last_load: None,
            loads_known: 0,
            textures_known: 0,
        }
    }

    fn part(&mut self, code: &[Instr], part: &'static str) -> Result<(), String> {
        // A part starts with no register known but `r0l`, 0: the thread is
        // active (Mesa's `begin_cf`, as the translation sets it).
        self.regs = [None; REG_HALVES];
        self.writers = [None; REG_HALVES];
        self.origins = std::array::from_fn(|h| Some(Origin::Unwritten(h as u16)));
        self.regs[0] = Some(0);
        let index: HashMap<usize, usize> = code
            .iter()
            .enumerate()
            .map(|(n, i)| (i.offset, n))
            .collect();
        let end = code.last().map_or(0, |i| i.offset + i.len());
        let mut pc = 0;
        while let Some(ins) = code.get(pc) {
            self.out.steps += 1;
            self.at = (ins.op, ins.offset);
            self.cause = Some(self.cause_of(ins));
            if self.out.steps > MAX_STEPS {
                return Err(format!(
                    "the {part} at +{:#x}: more than {MAX_STEPS} instructions run",
                    ins.offset
                ));
            }
            let name =
                |why: String| format!("the {part} at +{:#x}: {}: {why}", ins.offset, ins.op.name());
            let active = self.active().map_err(name)?;
            let jump = match ins.op {
                Op::JmpAny | Op::JmpNone => {
                    let taken = (ins.op == Op::JmpAny) == active;
                    if taken {
                        let target = ins.offset as i64
                            + i64::from(ins.immediate("offset").unwrap_or(0) as u32 as i32);
                        if usize::try_from(target).is_ok_and(|t| t == end) {
                            return Ok(());
                        }
                        let to = usize::try_from(target)
                            .ok()
                            .and_then(|t| index.get(&t))
                            .ok_or_else(|| {
                                name(format!(
                                    "a jump to {target:#x}, not an instruction of the part"
                                ))
                            })?;
                        Some(*to)
                    } else {
                        None
                    }
                }
                Op::PopExec
                | Op::IfIcmp
                | Op::ElseIcmp
                | Op::WhileIcmp
                | Op::UpdateExec
                | Op::IfFcmp
                | Op::ElseFcmp
                | Op::WhileFcmp => {
                    self.flow(ins).map_err(name)?;
                    None
                }
                Op::Stop if active => return Ok(()),
                _ if !active => {
                    // An inactive thread writes nothing; what it would
                    // refuse to write it still refuses, so that a form no
                    // source names is never passed over.
                    refused(ins).map_err(name)?;
                    None
                }
                _ => {
                    self.instr(ins, part == "preamble").map_err(name)?;
                    None
                }
            };
            pc = jump.unwrap_or(pc + 1);
        }
        Ok(())
    }

    /// A part run as a dispatch ([`dispatch`]): what the run went through.
    fn part_dispatch(
        &mut self,
        code: &[Instr],
        part: &'static str,
        loads: Loads,
    ) -> Result<Vec<Instr>, String> {
        self.regs = [None; REG_HALVES];
        self.writers = [None; REG_HALVES];
        self.origins = std::array::from_fn(|h| Some(Origin::Unwritten(h as u16)));
        self.regs[0] = Some(0);
        self.exec = vec![(0, true)];
        let index: HashMap<usize, usize> = code
            .iter()
            .enumerate()
            .map(|(n, i)| (i.offset, n))
            .collect();
        let end = code.last().map_or(0, |i| i.offset + i.len());
        let mut trace: Vec<Instr> = Vec::new();
        let mut pc = 0;
        while let Some(ins) = code.get(pc) {
            self.out.steps += 1;
            self.at = (ins.op, ins.offset);
            self.cause = Some(self.cause_of(ins));
            if self.out.steps > MAX_STEPS {
                return Err(format!(
                    "the {part} at +{:#x}: more than {MAX_STEPS} instructions run",
                    ins.offset
                ));
            }
            let name =
                |why: String| format!("the {part} at +{:#x}: {}: {why}", ins.offset, ins.op.name());
            let any = self.exec.iter().any(|(_, a)| *a);
            let all = self.exec.iter().all(|(_, a)| *a);
            let mut next = pc + 1;
            match ins.op {
                Op::JmpAny | Op::JmpNone => {
                    let taken = match ins.op {
                        Op::JmpNone => !any,
                        _ if all => true,
                        _ if !any => false,
                        _ => {
                            return Err(name(format!(
                                "a jmp_any where the run cannot tell whether a thread is active ({})",
                                self.unknown_flow.as_deref().unwrap_or("?")
                            )));
                        }
                    };
                    if taken {
                        let target = ins.offset as i64
                            + i64::from(ins.immediate("offset").unwrap_or(0) as u32 as i32);
                        if usize::try_from(target).is_ok_and(|t| t == end) {
                            break;
                        }
                        next = usize::try_from(target)
                            .ok()
                            .and_then(|t| index.get(&t))
                            .copied()
                            .ok_or_else(|| {
                                name(format!(
                                    "a jump to {target:#x}, not an instruction of the part"
                                ))
                            })?;
                    }
                }
                Op::PopExec
                | Op::IfIcmp
                | Op::ElseIcmp
                | Op::WhileIcmp
                | Op::UpdateExec
                | Op::IfFcmp
                | Op::ElseFcmp
                | Op::WhileFcmp => {
                    trace.push(ins.clone());
                    self.flow_all(ins, part).map_err(name)?;
                }
                Op::Stop if all => break,
                Op::Stop if any => {
                    // The active threads end; the others go on.
                    trace.push(ins.clone());
                    self.exec.retain(|(_, a)| !*a);
                    self.sync_exec();
                }
                _ if !any => {
                    refused_dispatch(ins, part == "preamble").map_err(name)?;
                }
                _ => {
                    let mut given = ins.clone();
                    if matches!(ins.op, Op::Smpf | Op::Smpi)
                        && ins.srcs[0].kind == Kind::None
                        && ins.srcs[1].kind == Kind::Reg
                        && let Ok(Some(slot)) = self.read(&ins.srcs[1], 0, false)
                    {
                        given.srcs[1] = Operand {
                            kind: Kind::Ts,
                            value: i64::from(slot),
                            ..ins.srcs[1]
                        };
                        self.textures_known += 1;
                    }
                    if ins.op == Op::StTile && tile_store_register(ins).is_some() {
                        self.placed_store(&mut given).map_err(name)?;
                    }
                    self.last_load = None;
                    self.instr_dispatch(ins, part == "preamble", all)
                        .map_err(name)?;
                    match self.last_load.take() {
                        Some(values) if ins.op == Op::Load && loads == Loads::Values => {
                            for (h, v) in values {
                                trace.push(ldimm16(h, v).map_err(name)?);
                            }
                            self.loads_known += 1;
                        }
                        _ => trace.push(given),
                    }
                }
            }
            pc = next;
        }
        // The part ends with its `stop`, laid out with no gap.
        if let Some(stop) = code.last().filter(|i| i.op == Op::Stop) {
            trace.push(stop.clone());
        }
        let mut at = 0;
        for ins in &mut trace {
            ins.offset = at;
            at += ins.len();
        }
        Ok(trace)
    }

    /// G473: an `st_tile` whose samples and tile offset a register holds, as
    /// one that names both itself.
    fn placed_store(&mut self, ins: &mut Instr) -> Step<()> {
        let Some(register) = tile_store_register(ins) else {
            return Ok(());
        };
        let word = self
            .read(&register, 0, false)?
            .ok_or("its samples and tile offset are in a register the run does not know (G473)")?;
        let [samples, offset] = (word as u16).to_le_bytes();
        ins.srcs[2].value = i64::from(samples);
        let at = ins.immediate("offset").unwrap_or(0) + u64::from(offset);
        for (name, value) in &mut ins.imms {
            if *name == "offset" {
                *value = at;
            }
        }
        // The bit is read: what follows takes the store as it names itself.
        ins.bytes[2] &= !0x80;
        Ok(())
    }

    /// `r0l` after a control flow instruction, for each value it may hold.
    fn flow_all(&mut self, ins: &Instr, part: &str) -> Step<()> {
        let mut memo: Option<Option<bool>> = None;
        let mut first: Option<String> = None;
        let mut new: Vec<(u16, bool)> = Vec::new();
        for (v, _) in self.exec.clone() {
            if v == UNKNOWN {
                return Err(
                    "r0l, which an instruction wrote with a value the run does not know".into(),
                );
            }
            let mut c = || -> Step<Option<bool>> {
                if memo.is_none() {
                    memo = Some(match self.condition(ins) {
                        Ok(b) => Some(b),
                        Err(why) => {
                            first = Some(format!(
                                "the {part} at +{:#x}: {}: {why}",
                                ins.offset,
                                ins.op.name()
                            ));
                            None
                        }
                    });
                }
                Ok(memo.flatten())
            };
            for n in exec_after(ins, u32::from(v), &mut c)? {
                let n = u16::try_from(n)
                    .ok()
                    .filter(|n| *n != UNKNOWN)
                    .ok_or("r0l past 16 bits")?;
                if !new.contains(&(n, n == 0)) {
                    new.push((n, n == 0));
                }
            }
        }
        if self.unknown_flow.is_none() {
            self.unknown_flow = first;
        }
        new.sort_unstable();
        self.exec = new;
        self.sync_exec();
        Ok(())
    }

    /// `r0l` as a register: known where every thread holds one value.
    fn sync_exec(&mut self) {
        self.exec.sort_unstable();
        self.exec.dedup();
        let first = self.exec.first().map(|(v, _)| *v);
        self.regs[0] = first.filter(|v| *v != UNKNOWN && self.exec.iter().all(|(w, _)| w == v));
    }

    /// One instruction other than control flow that some thread may run
    /// (`all`: every thread runs it), in a run of a dispatch: the run
    /// needs what it computes only for the control flow, so a value it
    /// cannot compute is unknown rather than refused, and a write that no
    /// instruction reads back (the tile, the sample mask, the depth, an
    /// `imgwblk`) is passed.
    fn instr_dispatch(&mut self, ins: &Instr, preamble: bool, all: bool) -> Step<()> {
        refused_dispatch(ins, preamble)?;
        let regs: Vec<u16> = ins
            .dests
            .iter()
            .filter(|d| d.kind == Kind::Reg)
            .flat_map(|d| d.halves().collect::<Vec<_>>())
            .collect();
        match ins.op {
            Op::StTile | Op::ZsEmit | Op::SampleMask => {}
            Op::StackAdjust => {}
            Op::StackStore => self.stack_store(ins, all),
            Op::StackLoad if self.stack_load(ins)? => {}
            Op::Imgwblk => self.out.reached += 1,
            _ => {
                if let Err(why) = self.instr(ins, preamble) {
                    if ins
                        .dests
                        .iter()
                        .any(|d| !matches!(d.kind, Kind::Reg | Kind::None))
                    {
                        return Err(why);
                    }
                    for h in &regs {
                        self.set(*h, None)?;
                    }
                }
            }
        }
        if ins.op == Op::Load {
            // What the threads that run it load, where the run knows it.
            self.last_load = regs
                .iter()
                .map(|h| self.regs[usize::from(*h)].map(|v| (*h, v)))
                .collect();
        }
        if regs.contains(&0) {
            // A write of `r0l` (a break, or `r0` used as any register):
            // the counter of the threads that run it, not their flag.
            let v = self.regs[0].unwrap_or(UNKNOWN);
            for (c, active) in self.exec.iter_mut() {
                if *active {
                    *c = v;
                }
            }
        }
        if !all {
            // Not every thread writes: what a register holds differs, and
            // so does a uniform the preamble stores.
            for h in regs.iter().filter(|h| **h != 0) {
                self.set(*h, None)?;
            }
            if ins.op == Op::UniformStore {
                for h in ins.dests[0].halves() {
                    self.uniforms.insert(h, None);
                    self.stored.insert(h, (ins.offset, None));
                }
            }
        }
        self.sync_exec();
        Ok(())
    }

    /// The first half of the stack that `ins` reaches through its registers
    /// `value`, and `None` for a form that the run does not follow: an offset
    /// that it does not know, an element of a byte or one that converts,
    /// registers of another size than the element's.
    fn stack_half(&self, ins: &Instr, value: &Operand, index: &Operand) -> Option<u32> {
        let format = isa::enum_name(isa::FORMAT, ins.modifier("format").unwrap_or(0));
        let mask = ins.modifier("mask").unwrap_or(0);
        let plain = matches!((format, value.size), (Some("i16"), 16) | (Some("i32"), 32))
            && value.kind == Kind::Reg
            && ins.modifier("shift").unwrap_or(0) == 0
            && mask & (mask + 1) == 0
            && mask.count_ones() == u32::from(value.count);
        let at = match index.kind {
            Kind::Imm => index.value as u32,
            Kind::Reg if index.size == 32 => {
                let at = self.read(index, 0, false).ok().flatten()?;
                // Card #3483 puts the place of the stack's top here, in a
                // program with functions. Without one it is 0.
                at.wrapping_add(ins.immediate("stack_base").unwrap_or(0) as u32)
            }
            _ => return None,
        };
        plain.then_some(at / 2)
    }

    /// G2066: a `stack_store` in a run of a dispatch. A store that not every
    /// thread runs leaves its halves not known, and one of a form that the
    /// run does not follow leaves the whole stack so.
    fn stack_store(&mut self, ins: &Instr, all: bool) {
        let (value, index) = (&ins.srcs[0], &ins.srcs[1]);
        let own = Origin::Op(ins.op, ins.offset, None);
        let Some(at) = self.stack_half(ins, value, index) else {
            self.stack.clear();
            self.stack_lost = Some(own);
            return;
        };
        for (n, h) in value.halves().enumerate() {
            let v = match self.reg(h) {
                Some(v) if all => Ok(v),
                Some(_) => Err(own),
                None => Err(self.origins[usize::from(h)].unwrap_or(own)),
            };
            self.stack.insert(at + n as u32, v);
        }
    }

    /// G2066: a `stack_load` in a run of a dispatch, of halves that the run
    /// knows or not. `false` for a form it does not follow.
    fn stack_load(&mut self, ins: &Instr) -> Step<bool> {
        let (dest, index) = (&ins.dests[0], &ins.srcs[0]);
        let Some(at) = self.stack_half(ins, dest, index) else {
            return Ok(false);
        };
        let own = self.cause;
        for (n, h) in dest.halves().enumerate() {
            let v = self.stack.get(&(at + n as u32)).copied();
            self.cause = match v {
                Some(Err(from)) => Some(from),
                _ => self.stack_lost.or(own),
            };
            self.set(h, v.and_then(Result::ok))?;
        }
        self.cause = own;
        Ok(true)
    }

    /// Whether the thread is active: `r0l` is 0.
    fn active(&self) -> Step<bool> {
        self.regs[0]
            .map(|r| r == 0)
            .ok_or_else(|| "r0l, the execution counter, is not known".into())
    }

    /// One control flow instruction: the new `r0l` (`translate/flow.rs`).
    /// The condition is read only where it decides.
    fn flow(&mut self, ins: &Instr) -> Step<()> {
        let v = u32::from(self.regs[0].ok_or("r0l, the execution counter, is not known")?);
        let mut c = || self.condition(ins).map(Some);
        let new = exec_after(ins, v, &mut c)?;
        self.regs[0] = Some(new[0] as u16);
        Ok(())
    }

    /// The condition of a control flow instruction.
    fn condition(&self, ins: &Instr) -> Step<bool> {
        let cond = ins.modifier("cond").unwrap_or(0);
        match ins.op {
            Op::IfIcmp | Op::ElseIcmp | Op::WhileIcmp => {
                self.icmp(cond, &ins.srcs[0], &ins.srcs[1])
            }
            _ => self.fcmp(cond, &ins.srcs[0], &ins.srcs[1]),
        }
    }

    fn instr(&mut self, ins: &Instr, preamble: bool) -> Step<()> {
        match ins.op {
            Op::Ldimm16 | Op::Ldimm32 => {
                if ins.is_ldimm32_with_kill() {
                    return Err("ldimm32 with kill (G2397)".into());
                }
                let imm = ins.immediate("imm").ok_or("no immediate")?;
                self.write(&ins.dests[0], 0, Some(imm as u32))?;
            }
            Op::Mov | Op::Not => {
                let v = self.read(&ins.srcs[0], 0, false)?;
                let v = if ins.op == Op::Not { v.map(|v| !v) } else { v };
                self.write(&ins.dests[0], 0, v)?;
            }
            Op::Zero
            | Op::And
            | Op::Andn1
            | Op::Andn2
            | Op::Xor
            | Op::Or
            | Op::Nor
            | Op::Xnor
            | Op::Orn1
            | Op::Orn2
            | Op::Nand
            | Op::One => {
                self.bitop(ins)?;
            }
            Op::Iadd | Op::Isub | Op::Imul | Op::Imadd | Op::Imsub => self.imad(ins)?,
            Op::Shl | Op::Shr | Op::Bfi | Op::Bfeil | Op::Extr | Op::Shlhi | Op::Shrhi => {
                let v = self.bitfield(ins)?;
                self.write(&ins.dests[0], 0, v)?;
            }
            Op::Asr | Op::Asrh => {
                let v = self.asr(ins)?;
                self.write(&ins.dests[0], 0, v)?;
            }
            // `bitrev`, `popcnt` and `ffs` of a zero-extended source (the
            // translation's `unary`): `ffs` is the index of the highest set
            // bit, -1 for none.
            Op::Bitrev | Op::Popcnt | Op::Ffs => {
                let v = self.read(&ins.srcs[0], 0, false)?.map(|a| match ins.op {
                    Op::Bitrev => a.reverse_bits(),
                    Op::Popcnt => a.count_ones(),
                    _ => a.checked_ilog2().unwrap_or(u32::MAX),
                });
                self.write(&ins.dests[0], 0, v)?;
            }
            // `intl` (the translation's `interleave`): the low 16 bits of
            // the first source at the even bits, the second's at the odd.
            Op::Intl => {
                let spread = |v: u32| (0..16).fold(0u32, |r, b| r | ((v >> b) & 1) << (2 * b));
                let a = self.read(&ins.srcs[0], 0, false)?;
                let b = self.read(&ins.srcs[1], 0, false)?;
                let v = a.zip(b).map(|(a, b)| spread(a) | spread(b) << 1);
                self.write(&ins.dests[0], 0, v)?;
            }
            Op::Icsel | Op::Fcsel => {
                let cond = ins.modifier("condition").unwrap_or(0);
                let c = if ins.op == Op::Icsel {
                    self.icmp(cond, &ins.srcs[0], &ins.srcs[1])
                } else {
                    self.fcmp(cond, &ins.srcs[0], &ins.srcs[1])
                };
                let x = self.read(&ins.srcs[2], 0, false)?;
                let y = self.read(&ins.srcs[3], 0, false)?;
                // A condition that is not known gives a value that is not,
                // unless both sides agree.
                let v = match c {
                    Ok(true) => x,
                    Ok(false) => y,
                    Err(_) if x.is_some() && x == y => x,
                    Err(_) => None,
                };
                self.write(&ins.dests[0], 0, v)?;
            }
            Op::Load => self.load(ins)?,
            Op::UniformStore if preamble => {
                let (d, s) = (ins.dests[0], ins.srcs[0]);
                let to: Vec<u16> = d.halves().collect();
                let from: Vec<u16> = s.halves().collect();
                if d.kind != Kind::Uniform || s.kind != Kind::Reg || to.len() != from.len() {
                    return Err("the uniform and the registers differ in size".into());
                }
                for (u, r) in to.into_iter().zip(from) {
                    let v = self.reg(r);
                    self.uniforms.insert(u, v);
                    if v.is_none() {
                        let from = self.origins.get(usize::from(r)).copied().flatten();
                        self.stored.insert(u, (ins.offset, from));
                    } else {
                        self.stored.remove(&u);
                    }
                }
            }
            Op::Imgwblk => self.imgwblk(ins)?,
            _ => {
                refused(ins)?;
                // Every other instruction writes registers only, with a
                // value the thread cannot know before it runs.
                for d in &ins.dests {
                    if d.kind == Kind::Reg {
                        for h in d.halves() {
                            self.set(h, None)?;
                        }
                    } else if d.kind != Kind::None {
                        return Err("a destination that is not a register".into());
                    }
                }
            }
        }
        Ok(())
    }

    fn reg(&self, h: u16) -> Option<u16> {
        self.regs.get(usize::from(h)).copied().flatten()
    }

    fn set(&mut self, h: u16, v: Option<u16>) -> Step<()> {
        let slot = self
            .regs
            .get_mut(usize::from(h))
            .ok_or_else(|| format!("register half {h}, past the register file"))?;
        *slot = v;
        self.writers[usize::from(h)] = Some(self.at);
        self.origins[usize::from(h)] = if v.is_some() { None } else { self.cause };
        Ok(())
    }

    fn half(&self, reg: bool, h: u16) -> Option<u16> {
        if reg {
            self.reg(h)
        } else {
            self.uniforms.get(&h).copied().flatten()
        }
    }

    /// Element `i` of a 16-bit or 32-bit source as 32 bits, a 16-bit one
    /// sign-extended when `signed`, else zero-extended (the translation's
    /// `read`); `None` where it is not known.
    fn read(&self, o: &Operand, i: u16, signed: bool) -> Step<Option<u32>> {
        match o.kind {
            Kind::Imm => Ok(Some(o.value as u32)),
            Kind::Reg | Kind::Uniform => {
                let reg = o.kind == Kind::Reg;
                let base = (o.value as u16).wrapping_add(i * u16::from(o.size / 16));
                Ok(match o.size {
                    16 => self.half(reg, base).map(|h| {
                        if signed {
                            h as i16 as i32 as u32
                        } else {
                            u32::from(h)
                        }
                    }),
                    32 => match (self.half(reg, base), self.half(reg, base + 1)) {
                        (Some(lo), Some(hi)) => Some(u32::from(lo) | u32::from(hi) << 16),
                        _ => None,
                    },
                    other => return Err(format!("a {other}-bit source read as 32 bits")),
                })
            }
            _ => Err(format!("a source of kind {:?}", o.kind)),
        }
    }

    /// A source as 64 bits (the translation's `read_wide`): a 64-bit pair
    /// whole, else extended by its `sx`.
    fn read_wide(&self, o: &Operand) -> Step<Option<u64>> {
        if o.size == 64 && matches!(o.kind, Kind::Reg | Kind::Uniform) {
            let reg = o.kind == Kind::Reg;
            let base = o.value as u16;
            let mut v = 0u64;
            for k in 0..4 {
                let Some(h) = self.half(reg, base + k) else {
                    return Ok(None);
                };
                v |= u64::from(h) << (16 * k);
            }
            return Ok(Some(v));
        }
        let v = self.read(o, 0, o.sx)?;
        Ok(v.map(|v| {
            if o.sx {
                v as i32 as i64 as u64
            } else {
                u64::from(v)
            }
        }))
    }

    /// Write element `i` of a register destination, truncated to its size.
    fn write(&mut self, o: &Operand, i: u16, v: Option<u32>) -> Step<()> {
        if o.kind != Kind::Reg {
            return Err(format!("a destination of kind {:?}", o.kind));
        }
        let base = (o.value as u16).wrapping_add(i * u16::from(o.size / 16));
        match o.size {
            16 => self.set(base, v.map(|v| v as u16)),
            32 => {
                self.set(base, v.map(|v| v as u16))?;
                self.set(base + 1, v.map(|v| (v >> 16) as u16))
            }
            64 => self.write64(o, v.map(u64::from)),
            other => Err(format!("a {other}-bit destination")),
        }
    }

    fn write64(&mut self, o: &Operand, v: Option<u64>) -> Step<()> {
        let base = o.value as u16;
        for k in 0..4 {
            self.set(base + k, v.map(|v| (v >> (16 * k)) as u16))?;
        }
        Ok(())
    }

    /// An integer comparison (the translation's `icmp`).
    fn icmp(&self, cond: u32, a: &Operand, b: &Operand) -> Step<bool> {
        let cond = isa::enum_name(isa::ICOND, cond).ok_or("a condition with no name")?;
        let signed = matches!(cond, "seq" | "slt" | "sgt" | "nseq" | "sgte" | "slte");
        let (Some(x), Some(y)) = (self.read(a, 0, signed)?, self.read(b, 0, signed)?) else {
            return Err(self.unknown("a condition on", &[*a, *b]));
        };
        let (sx, sy) = (x as i32, y as i32);
        Ok(match cond {
            "ieq" | "seq" => x == y,
            "ine" | "nseq" => x != y,
            "ult" => x < y,
            "ugt" => x > y,
            "ugte" => x >= y,
            "ulte" => x <= y,
            "slt" => sx < sy,
            "sgt" => sx > sy,
            "sgte" => sx >= sy,
            _ => sx <= sy,
        })
    }

    /// A float source as a 32-bit float (the translation's `read_float`):
    /// a half widened, a minifloat immediate, then `abs` and `neg`.
    fn read_float(&self, o: &Operand) -> Step<Option<f32>> {
        let f = match o.kind {
            Kind::Fimm => isa::minifloat(o.value as u8),
            Kind::Reg | Kind::Uniform => match (self.read(o, 0, false)?, o.size) {
                (None, _) => return Ok(None),
                (Some(bits), 16) => vmlab_hv_agx::exec::f16_to_f32(bits as u16),
                (Some(bits), _) => f32::from_bits(bits),
            },
            other => return Err(format!("a float source of kind {other:?}")),
        };
        let f = if o.abs { f.abs() } else { f };
        Ok(Some(if o.neg { -f } else { f }))
    }

    /// A float comparison (the translation's `fcmp`): ordered, `ltn` and
    /// `gtn` also true where the second source is a NaN, an `n` after the
    /// `f` the negation.
    fn fcmp(&self, cond: u32, a: &Operand, b: &Operand) -> Step<bool> {
        let name = isa::enum_name(isa::FCOND, cond).ok_or("a condition with no name")?;
        let (Some(x), Some(y)) = (self.read_float(a)?, self.read_float(b)?) else {
            return Err(self.unknown("a float condition on", &[*a, *b]));
        };
        let (negate, base) = match name.strip_prefix("fn") {
            Some(rest) => (true, rest),
            None => (false, &name[1..]),
        };
        let c = match base {
            "eq" => x == y,
            "lt" => x < y,
            "gt" => x > y,
            "gte" => x >= y,
            "lte" => x <= y,
            "ltn" => y.is_nan() || x < y,
            "gtn" => y.is_nan() || x > y,
            other => return Err(format!("condition {other}")),
        };
        Ok(c != negate)
    }

    /// The refusal of `what` a value the thread cannot know before it
    /// runs, naming each source that is not known and what wrote it.
    /// Where a value that `ins` cannot compute comes from: the first
    /// source that is not known, for an instruction the run computes, else
    /// the instruction itself.
    fn cause_of(&self, ins: &Instr) -> Origin {
        let computed = matches!(
            ins.op,
            Op::Ldimm16
                | Op::Ldimm32
                | Op::Mov
                | Op::Not
                | Op::Zero
                | Op::And
                | Op::Andn1
                | Op::Andn2
                | Op::Xor
                | Op::Or
                | Op::Nor
                | Op::Xnor
                | Op::Orn1
                | Op::Orn2
                | Op::Nand
                | Op::One
                | Op::Iadd
                | Op::Isub
                | Op::Imul
                | Op::Imadd
                | Op::Imsub
                | Op::Shl
                | Op::Shr
                | Op::Bfi
                | Op::Bfeil
                | Op::Extr
                | Op::Shlhi
                | Op::Shrhi
                | Op::Asr
                | Op::Asrh
                | Op::Bitrev
                | Op::Popcnt
                | Op::Ffs
                | Op::Intl
                | Op::Icsel
                | Op::Fcsel
                | Op::UniformStore
        );
        let own = Origin::Op(ins.op, ins.offset, ins.modifier("sr"));
        if !computed {
            return own;
        }
        ins.srcs
            .iter()
            .find_map(|o| self.origin_of(o))
            .unwrap_or(own)
    }

    /// Where the first half of `o` that is not known came from.
    fn origin_of(&self, o: &Operand) -> Option<Origin> {
        let reg = o.kind == Kind::Reg;
        if !reg && o.kind != Kind::Uniform {
            return None;
        }
        let h = o.halves().find(|h| self.half(reg, *h).is_none())?;
        Some(if reg {
            self.origins
                .get(usize::from(h))
                .copied()
                .flatten()
                .unwrap_or(Origin::Unwritten(h))
        } else {
            Origin::Uniform(h)
        })
    }

    /// [`Origin::describe`], a uniform half the preamble stored named by
    /// that store.
    fn describe(&self, o: Origin) -> String {
        match o {
            Origin::Uniform(h) => self.uniform_name(h),
            other => other.describe(),
        }
    }

    /// A uniform half the run does not know: one no uniform word fills, or
    /// one the preamble stored with a value the run did not know (G26 of
    /// the YC9 run m2).
    fn uniform_name(&self, h: u16) -> String {
        match self.stored.get(&h) {
            Some((at, Some(from))) => format!(
                "uniform half {h}, stored by the preamble at +{at:#x} from {}",
                from.describe()
            ),
            Some((at, None)) => format!(
                "uniform half {h}, stored by the preamble at +{at:#x}, which not every thread ran"
            ),
            None => format!("uniform half {h}, which no uniform word fills"),
        }
    }

    fn unknown(&self, what: &str, sources: &[Operand]) -> String {
        let mut names = Vec::new();
        for o in sources {
            let reg = o.kind == Kind::Reg;
            if !reg && o.kind != Kind::Uniform {
                continue;
            }
            let missing: Vec<u16> = o
                .halves()
                .filter(|h| self.half(reg, *h).is_none())
                .collect();
            let Some(h) = missing.first() else {
                continue;
            };
            names.push(if reg {
                let since = self.origin_of(o).map_or_else(String::new, |origin| {
                    format!(", from {}", self.describe(origin))
                });
                match self.writers.get(usize::from(*h)).copied().flatten() {
                    Some((op, at)) => {
                        format!(
                            "register half {h}, written by {} at +{at:#x}{since}",
                            op.name()
                        )
                    }
                    None => format!("register half {h}, which nothing of the part wrote"),
                }
            } else {
                self.uniform_name(*h)
            });
        }
        format!(
            "{what} a value the thread cannot know before it runs ({})",
            names.join("; ")
        )
    }

    /// The two-source bit operations by their truth table.
    fn bitop(&mut self, ins: &Instr) -> Step<()> {
        let tt: u32 = match ins.op {
            Op::Zero => 0b0000,
            Op::And => 0b1000,
            Op::Andn1 => 0b0100,
            Op::Andn2 => 0b0010,
            Op::Xor => 0b0110,
            Op::Or => 0b1110,
            Op::Nor => 0b0001,
            Op::Xnor => 0b1001,
            Op::Orn1 => 0b1101,
            Op::Orn2 => 0b1011,
            Op::Nand => 0b0111,
            _ => 0b1111,
        };
        let of = |a: u32, b: u32| {
            let mut r = 0;
            for (bit, (x, y)) in [(!a, !b), (a, !b), (!a, b), (a, b)].into_iter().enumerate() {
                if tt & (1 << bit) != 0 {
                    r |= x & y;
                }
            }
            r
        };
        // G1970: a bit of the result is known where each value of the bits
        // that are not known gives the same.
        let (a, no_a) = self.read_halves(&ins.srcs[0])?;
        let (b, no_b) = self.read_halves(&ins.srcs[1])?;
        let r = of(a, b);
        let same = !(r ^ of(a | no_a, b)) & !(r ^ of(a, b | no_b)) & !(r ^ of(a | no_a, b | no_b));
        let d = ins.dests[0];
        if d.kind != Kind::Reg || !matches!(d.size, 16 | 32) {
            return self.write(&d, 0, (same == u32::MAX).then_some(r));
        }
        for (n, half) in d.halves().enumerate() {
            let [r, same] = [r, same].map(|v| (v >> (16 * n)) as u16);
            self.set(half, (same == u16::MAX).then_some(r))?;
        }
        Ok(())
    }

    /// A source as [`Self::read`] gives it, zero-extended, with the bits of the
    /// halves that are not known: they are 0 in the value and 1 in the mask.
    fn read_halves(&self, o: &Operand) -> Step<(u32, u32)> {
        if let Some(v) = self.read(o, 0, false)? {
            return Ok((v, 0));
        }
        let (mut value, mut missing) = (0, 0);
        for (n, h) in o.halves().enumerate() {
            match self.half(o.kind == Kind::Reg, h) {
                Some(v) => value |= u32::from(v) << (16 * n),
                None => missing |= 0xffff << (16 * n),
            }
        }
        Ok((value, missing))
    }

    /// `iadd`, `isub`, `imul`, `imadd` and `imsub` (the translation's
    /// `imad`).
    fn imad(&mut self, ins: &Instr) -> Step<()> {
        let d = ins.dests[0];
        let (a, b, c) = match ins.op {
            Op::Iadd | Op::Isub => (ins.srcs[0], None, Some(ins.srcs[1])),
            Op::Imul => (ins.srcs[0], Some(ins.srcs[1]), None),
            _ => (ins.srcs[0], Some(ins.srcs[1]), Some(ins.srcs[2])),
        };
        let negate = matches!(ins.op, Op::Isub | Op::Imsub);
        let shift = ins.modifier("shift").unwrap_or(0);
        let sat = ins.modifier("sat") == Some(1);
        let sources: Vec<Operand> = [Some(a), b, c].into_iter().flatten().collect();
        let wide = d.size == 64 || sat || sources.iter().any(|s| s.size == 64);
        if !wide {
            let r = self.imad32(a, b, c, negate, shift)?;
            return self.write(&d, 0, r);
        }
        let r = self.imad64(a, b, c, negate, shift)?.map(|r| {
            if sat && shift == 0 && d.size <= 32 && sources.iter().all(|s| s.size <= 32) {
                let bits = u32::from(d.size);
                let v = r as i64;
                if sources.iter().any(|s| s.sx) {
                    v.clamp(-(1i64 << (bits - 1)), (1i64 << (bits - 1)) - 1) as u64
                } else {
                    v.clamp(0, (1i64 << bits) - 1) as u64
                }
            } else {
                r
            }
        });
        if d.size == 64 {
            self.write64(&d, r)
        } else {
            self.write(&d, 0, r.map(|r| r as u32))
        }
    }

    /// `a * b + (±c << shift)` in 32 bits, each source extended by its `sx`.
    fn imad32(
        &self,
        a: Operand,
        b: Option<Operand>,
        c: Option<Operand>,
        negate: bool,
        shift: u32,
    ) -> Step<Option<u32>> {
        let Some(mut r) = self.read(&a, 0, a.sx)? else {
            return Ok(None);
        };
        if let Some(b) = b {
            let Some(vb) = self.read(&b, 0, b.sx)? else {
                return Ok(None);
            };
            r = r.wrapping_mul(vb);
        }
        if let Some(c) = c {
            let Some(mut vc) = self.read(&c, 0, c.sx)? else {
                return Ok(None);
            };
            if negate {
                vc = vc.wrapping_neg();
            }
            r = r.wrapping_add(vc.checked_shl(shift).unwrap_or(0));
        }
        Ok(Some(r))
    }

    /// The same in 64 bits, a 64-bit source whole.
    fn imad64(
        &self,
        a: Operand,
        b: Option<Operand>,
        c: Option<Operand>,
        negate: bool,
        shift: u32,
    ) -> Step<Option<u64>> {
        let Some(mut r) = self.read_wide(&a)? else {
            return Ok(None);
        };
        if let Some(b) = b {
            let Some(vb) = self.read_wide(&b)? else {
                return Ok(None);
            };
            r = r.wrapping_mul(vb);
        }
        if let Some(c) = c {
            let Some(mut vc) = self.read_wide(&c)? else {
                return Ok(None);
            };
            if negate {
                vc = vc.wrapping_neg();
            }
            r = r.wrapping_add(vc.checked_shl(shift).unwrap_or(0));
        }
        Ok(Some(r))
    }

    /// The shifts and bit field operations but `asr` (the translation's
    /// `bitfield`).
    fn bitfield(&self, ins: &Instr) -> Step<Option<u32>> {
        let (base, value, amount) = match ins.op {
            Op::Shl | Op::Shr => (None, ins.srcs[0], ins.srcs[1]),
            _ => (Some(ins.srcs[0]), ins.srcs[1], ins.srcs[2]),
        };
        let m = ins.immediate("bitmask").unwrap_or(0) as u32;
        let mask: u64 = if m == 0 { 0xffff_ffff } else { (1u64 << m) - 1 };
        let Some(s) = self.read(&amount, 0, false)? else {
            return Ok(None);
        };
        let s = u64::from(s & 0x7f);
        let a = match base {
            Some(o) => match self.read(&o, 0, false)? {
                Some(v) => u64::from(v),
                None => return Ok(None),
            },
            None => 0,
        };
        let Some(b) = self.read(&value, 0, false)? else {
            return Ok(None);
        };
        let b = u64::from(b);
        let shl = |x: u64, by: u64| if by >= 64 { 0 } else { x << by };
        let shr = |x: u64, by: u64| if by >= 64 { 0 } else { x >> by };
        let keep = |a: u64, field: u64, value: u64| (a & !field) | (value & field);
        let r = match ins.op {
            Op::Shl | Op::Bfi => keep(a, shl(mask, s), shl(b & mask, s)),
            Op::Shr | Op::Bfeil => keep(a, mask, shr(b, s)),
            Op::Extr => shr((b << 32) | a, s) & mask,
            Op::Shlhi => {
                let ge = s >= 32;
                let over = if ge { s - 32 } else { 0 };
                let under = if ge { 0 } else { 32 - s };
                let moved = if ge { shl(b, over) } else { shr(b, under) };
                keep(a, shl(mask, over), moved)
            }
            _ => {
                // shrhi
                let capped = s.min(32);
                let field = shr(mask << 32, capped);
                keep(a, field, shr(b << 32, s))
            }
        };
        Ok(Some(r as u32))
    }

    /// `asr` and `asrh`, with no third source and no mask.
    fn asr(&self, ins: &Instr) -> Step<Option<u32>> {
        let third = ins.srcs[2];
        if third.kind != Kind::Imm || third.value != 0 || ins.immediate("bitmask") != Some(0) {
            return Err("asr with a third source or a mask".into());
        }
        let (Some(v), Some(s)) = (
            self.read(&ins.srcs[0], 0, true)?,
            self.read(&ins.srcs[1], 0, false)?,
        ) else {
            return Ok(None);
        };
        let mut v = v as i32 as i64;
        if ins.op == Op::Asrh {
            v <<= 32;
        }
        Ok(Some((v >> u64::from(s & 0x7f).min(63)) as u32))
    }

    /// `load` of `i8`, `i16` or `i32` elements from a 64-bit base and an
    /// index (the translation's `load`): each component of the mask the next
    /// element, zero-extended.
    fn load(&mut self, ins: &Instr) -> Step<()> {
        let (dest, base, index) = (ins.dests[0], ins.srcs[0], ins.srcs[1]);
        let size: u64 = match isa::enum_name(isa::FORMAT, ins.modifier("format").unwrap_or(0)) {
            Some("i8") => 1,
            Some("i16") => 2,
            Some("i32") => 4,
            other => {
                return Err(format!(
                    "the format {}, which converts: only i8, i16 and i32 are read here",
                    other.unwrap_or("?")
                ));
            }
        };
        if dest.kind != Kind::Reg || (dest.size == 16 && size == 4) {
            return Err("a 32-bit element into 16-bit registers".into());
        }
        if !matches!(base.kind, Kind::Reg | Kind::Uniform) || base.size != 64 {
            return Err("the base is not a 64-bit register or uniform pair".into());
        }
        let mask = ins.modifier("mask").unwrap_or(0);
        if mask.count_ones() != u32::from(dest.count) {
            return Err("the mask and the registers differ".into());
        }
        let base = self.read_wide(&base)?;
        let index = match index.kind {
            Kind::Imm => Some(index.value as u64),
            Kind::Reg => self.read(&index, 0, false)?.map(|v| {
                if index.sx {
                    v as i32 as i64 as u64
                } else {
                    u64::from(v)
                }
            }),
            _ => return Err("an index that is not a register or an immediate".into()),
        };
        let (Some(base), Some(index)) = (base, index) else {
            return Err(self.unknown("an address from", &[ins.srcs[0], ins.srcs[1]]));
        };
        self.out.loads += 1;
        let shift = u64::from(ins.modifier("shift").unwrap_or(0));
        let element = base.wrapping_add(index.wrapping_mul(size << shift));
        let mut n: u16 = 0;
        for c in 0..4u64 {
            if mask & (1 << c) == 0 {
                continue;
            }
            let at = element.wrapping_add(c * size);
            let mut bytes = [0u8; 4];
            (self.read)(at, &mut bytes[..size as usize])
                .map_err(|f| format!("a read of {size} byte(s) at {at:#x}: {f}"))?;
            self.write(&dest, n, Some(u32::from_le_bytes(bytes)))?;
            n += 1;
        }
        Ok(())
    }

    /// The store of one render target's tile: its offset from the first
    /// source, its texture state slot from the third, a slot or a register
    /// (the encoding of `AGX2.xml`'s texture operand).
    fn imgwblk(&mut self, ins: &Instr) -> Step<()> {
        let (offset, heap, texture, lod) = (ins.srcs[0], ins.srcs[1], ins.srcs[2], ins.srcs[4]);
        self.out.reached += 1;
        if heap.kind != Kind::None {
            return Err("a store through a texture heap".into());
        }
        if lod.kind != Kind::Imm || lod.value != 0 {
            return Err("a store of a level other than 0".into());
        }
        if ins.modifier("explicit_coords") != Some(0) || ins.modifier("rtz") != Some(0) {
            return Err("explicit coordinates or rtz".into());
        }
        if offset.kind != Kind::Reg {
            return Err("a tile offset not in a register".into());
        }
        let Some(offset_value) = self.read(&offset, 0, false)? else {
            return Err(self.unknown("a tile offset of", &[offset]));
        };
        let slot = match texture.kind {
            Kind::Ts => texture.value as u32,
            Kind::Reg => match self.read(&texture, 0, false)? {
                Some(v) => v,
                None => return Err(self.unknown("a texture state slot of", &[texture])),
            },
            other => return Err(format!("a texture of kind {other:?}")),
        };
        let (ms, layered) = match isa::enum_name(isa::DIM, ins.modifier("dim").unwrap_or(0)) {
            Some("2d") => (false, false),
            Some("2d_ms") => (true, false),
            Some("2d_array") => (false, true),
            Some("2d_ms_array") => (true, true),
            other => return Err(format!("dimension {}", other.unwrap_or("?"))),
        };
        let format =
            isa::enum_name(isa::FORMAT, ins.modifier("format").unwrap_or(0)).unwrap_or("?");
        let store = TileStore {
            offset: offset_value,
            slot,
            format,
            ms,
            layered,
        };
        // The same store again writes the same bytes.
        if !self.out.stores.contains(&store) {
            self.out.stores.push(store);
        }
        Ok(())
    }
}

/// The counter `r0l` of a thread at `v` after the control flow instruction
/// `ins` (`translate/flow.rs`): one value where the condition `c` is
/// known, both outcomes where it gives `None`. The condition is asked only
/// where it decides.
fn exec_after(ins: &Instr, v: u32, c: &mut dyn FnMut() -> Step<Option<bool>>) -> Step<Vec<u32>> {
    let n = ins.immediate("nest").unwrap_or(0) as u32;
    let mut pick = |t: u32, f: u32| -> Step<Vec<u32>> {
        Ok(match c()? {
            Some(true) => vec![t],
            Some(false) => vec![f],
            None if t == f => vec![t],
            None => vec![t, f],
        })
    };
    match ins.op {
        Op::PopExec => Ok(vec![v.saturating_sub(n)]),
        Op::UpdateExec => Ok(vec![v]),
        Op::IfIcmp | Op::IfFcmp if v != 0 => Ok(vec![v + n]),
        Op::IfIcmp | Op::IfFcmp => pick(v, 1),
        Op::ElseIcmp | Op::ElseFcmp if v == 0 => Ok(vec![n]),
        Op::ElseIcmp | Op::ElseFcmp if v == 1 => pick(0, 1),
        Op::ElseIcmp | Op::ElseFcmp => Ok(vec![v]),
        _ if v < n => pick(0, n),
        _ => Ok(vec![v]),
    }
}

/// [`refused`], in a run of a dispatch: the writes of the tile, the
/// sample mask and the depth, and `imgwblk`, are passed, and so is the
/// preamble's `uniform_store`, which the run computes (G26 of the YC9
/// run m1: the generic background program's preamble stores uniforms).
/// So are the writes of the thread's own stack (G2058, card #3484, mark
/// TR: long fragment shaders of 27.3.1 keep values there): the program
/// given back has them all, and the run follows the stack where it can
/// (G2066).
fn refused_dispatch(ins: &Instr, preamble: bool) -> Step<()> {
    match ins.op {
        Op::StTile | Op::ZsEmit | Op::SampleMask | Op::Imgwblk => Ok(()),
        Op::StackAdjust | Op::StackStore => Ok(()),
        Op::UniformStore if preamble => Ok(()),
        _ => refused(ins),
    }
}

/// The instructions a run refuses wherever it meets them: those that write
/// anything but registers, and the jumps it does not take.
fn refused(ins: &Instr) -> Step<()> {
    match ins.op {
        Op::Store
        | Op::Atomic
        | Op::Latomic
        | Op::Lstore
        | Op::StackStore
        | Op::StackAdjust
        | Op::StTile
        | Op::Imgw
        | Op::TexStateStore
        | Op::SamplerStateStore
        | Op::ZsEmit
        | Op::SampleMask
        | Op::StVar
        | Op::UniformStore => Err("a write of something other than registers".into()),
        Op::Call | Op::CallReg | Op::Ret | Op::JmpIncomplete | Op::Trap => {
            Err("a jump the run does not take".into())
        }
        _ => Ok(()),
    }
}
