//! Textures and samplers by descriptor in memory, the constant case (asahi
//! GZ23, GS3 GP-j: rung 1 of GD18 as `GZ21-REPORT.md` changed it, and GD19;
//! `hv/docs/plans/phase-asahi/GS1-GPU.md`).
//!
//! Mesa's Vulkan driver binds no texture in a shader's word list. A shader
//! takes the 24 bytes of a texture descriptor, or the 8 of a sampler, from
//! guest memory at a 64-bit base in a uniform register (the address of a
//! descriptor set, which the word list loads) plus a byte offset (GF35). It
//! does so in two forms (F1 of GZ21):
//!
//! - **A state store of the preamble** (`load ts<n>, du<m>, <offset>` and
//!   `load ss<n>, ...`, Mesa's `tex_state_store` and `sampler_state_store`):
//!   the descriptor is copied into a state slot, which the main part
//!   samples as it samples a slot of a `USC Texture` word.
//! - **The memory form of a sample**: `smpf` or `smpi` with the base and an
//!   offset register in place of the slot.
//!
//! This module finds, for each, the base and the offset before the draw:
//! [`descriptors`]. The offset is an immediate, or a register whose value
//! the **trace** knows: a half that the program writes exactly once, before
//! the first control flow instruction of its part, from an immediate or
//! from halves that the trace knows (`ldimm`, `mov`, and the `mov` into a
//! uniform register of a preamble). So a constant that the preamble puts
//! into a uniform register for the main part (class C of GZ21) is followed
//! too. The base must be a uniform pair that the program never writes: its
//! value is the word list's, which the renderer reads. An offset of the
//! memory form that the main part computes is rung 2 ([`super::computed`],
//! GZ24), and so is one that the preamble computes for a sample of the
//! preamble (GZ31s). A state store whose offset the preamble computes (class B of
//! GZ21) keeps the key of its descriptor, and the samples of its slot take
//! the same table (GZ28v, [`Found::computed_slots`]). Anything else is
//! refused by name (GD8).
//!
//! A texture sampled in the memory form gets a slot of its own from
//! [`MEMORY_SLOT`], one per distinct base and offset, and its binding is
//! that number. The renderer reads each descriptor and binds the host copy
//! there as it binds a `USC Texture` word's.
//!
//! A sampler in a register (the custom border emulation of the Vulkan
//! driver, F2 of GZ21) is a handle into the job's **sampler heap** (GF36,
//! GD19): the module declares an array of [`Bindings::heap_samplers`] host
//! samplers at [`HEAP_BINDING`] and indexes it with the register less
//! [`HEAP_FIRST_HANDLE`], clamped to the array (GR8). A handle below
//! the first is a bound sampler state slot, whose samplers follow those of the
//! heap in the array (`Interface::heap_slots`, G3102), and one that names no such
//! slot takes the heap's last entry. In rung 1 the descriptor, and so the index loaded
//! from it, is one for the whole draw, so the index is dynamically uniform.
//! A job that names no heap but whose words bind sampler state slots
//! ([`Bindings::bound_samplers`], GZ24) has its register samplers index
//! those slots: Mesa's GL driver indexes an array of samplers by the bound
//! slot, and the array at [`HEAP_BINDING`] then holds the bound samplers,
//! element `i` slot `i`, with no first handle to subtract
//! (`Interface::heap_bound`).
//!
//! A PBE descriptor from the heap (GZ16e) is the operand of an `imgw` of
//! a multisampled store, which Mesa's GL driver makes bindless
//! (`agx_nir_needs_texture_crawl`): the base is the texture table's
//! address in a uniform pair and the offset a register the preamble fills
//! with a constant, which the trace follows. Each distinct base and offset
//! gets a slot of its own from [`HEAP_IMAGE_SLOT`] ([`heap_images`]), and
//! the device names the image by address of that slot, from the descriptor
//! it reads there. An offset the trace does not know is refused by the
//! `imgw`.
//!
//! Sources: GW2, Mesa at `mesa-26.3.1`: `isa/AGX2.xml` and
//! `compiler/agx_pack.c` (the two state stores), `compiler/agx_compile.c`
//! (`agx_emit_store_preamble`), `vulkan/hk_nir_lower_descriptors.c`
//! (`lower_tex`), `vulkan/hk_descriptor_set.h` (the sampled image
//! descriptor), `vulkan/hk_device.c` (the heap of 8-byte samplers). Read
//! for facts under D3, nothing copied.

use std::collections::HashMap;

use super::{Bindings, TranslateError};
use crate::isa::{Instr, Kind, Op, Operand};
use crate::program::Program;

/// The first slot of a texture sampled in the memory form; its binding is
/// its slot. State slots are 0 to 127.
pub const MEMORY_SLOT: u32 = 256;
/// The most textures one program samples in the memory form (GR8).
pub const MAX_MEMORY_TEXTURES: u32 = 64;
/// The binding of the array of the job's sampler heap. The executor
/// reports element `i` as binding `HEAP_BINDING + i`.
pub const HEAP_BINDING: u32 = 4096;
/// The sampler handle of the heap's first entry: the chip numbers the
/// samplers of the heap from 28, so a handle in a register is 28 plus the
/// entry (Mesa adds it on both drivers: `hk_descriptor_set.c` for
/// `sampler_index` and `clamp_0_sampler_index_or_negative`, and the GL
/// driver's `agx_uniforms.c`). Measured in GZ23's seam: an entry read at
/// the handle itself was an unfilled one.
pub const HEAP_FIRST_HANDLE: u32 = 28;
/// The most samplers of a heap the model binds: GR8's limit, over the
/// 4,000 that the Vulkan driver states.
pub const MAX_HEAP_SAMPLERS: u32 = 4096;

/// The first slot of an image whose PBE descriptor an `imgw` takes from
/// the heap (GZ16e): the slot of its image by address
/// (`Bindings::address_images`).
pub const HEAP_IMAGE_SLOT: u32 = 512;
/// The most PBE descriptors from the heap one program names (GR8).
pub const MAX_HEAP_IMAGES: u32 = 64;

/// A PBE descriptor that an `imgw` takes from the heap (GZ16e).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HeapImage {
    /// The uniform half at which the 64-bit base starts, which the program
    /// does not write.
    pub base: u16,
    /// The byte offset of the descriptor from the base.
    pub offset: u32,
    /// The slot of its image by address, from [`HEAP_IMAGE_SLOT`].
    pub slot: u32,
}

/// What a descriptor in memory is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DescriptorKind {
    /// A `Texture` descriptor, 24 bytes.
    Texture,
    /// A `Sampler` descriptor, 8 bytes.
    Sampler,
}

/// A descriptor a program takes from memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Descriptor {
    pub kind: DescriptorKind,
    /// The texture or sampler state slot it fills, or for a texture sampled
    /// in the memory form its slot from [`MEMORY_SLOT`].
    pub slot: u32,
    /// The uniform half at which the 64-bit base starts. The word list
    /// fills it, and the program does not write it unless `written` says so.
    pub base: u16,
    /// The byte offset from the base.
    pub offset: u32,
    /// G2558 (card #3640): the preamble computes the base, and a sample of the
    /// main part takes it. The renderer runs the preamble to know it.
    pub written: bool,
}

/// The descriptors of a program, and the slot of each sample in the memory
/// form, by its part and offset.
#[derive(Default)]
pub(super) struct Found {
    pub descriptors: Vec<Descriptor>,
    pub memory: HashMap<(bool, usize), u32>,
    /// The samples in the memory form whose offset the thread computes
    /// (rung 2, GZ24), or in the preamble the preamble computes (GZ31s),
    /// by their part (whether the preamble) and offset: the uniform half
    /// of the base, and the instruction (`smpf` or `smpi`).
    pub computed: HashMap<(bool, usize), (u16, Op)>,
    /// GZ28v: the state stores of the preamble whose offset the preamble
    /// computes (class B of GZ21), by whether a sampler and the slot, with
    /// the offset of the first: the samples of such a slot take the
    /// descriptor at the key the store kept, by the table of rung 2.
    pub computed_slots: HashMap<(bool, u32), usize>,
    /// The PBE descriptors the `imgw`s take from the heap (GZ16e), and the
    /// slot of each such `imgw` by its part and offset.
    pub heap_images: Vec<HeapImage>,
    pub heap_slots: HashMap<(bool, usize), u32>,
    /// GZ31z: the `imgw`s whose PBE descriptor is at the base in this
    /// uniform pair plus an offset the program computes, by their part and
    /// offset: rung 2 of an image write.
    pub computed_pbes: HashMap<(bool, usize), u16>,
    /// The level of each image load (`rw`) whose level register the trace
    /// knows by [`constant_in_reach`], by its part and offset (GZ26b4: a
    /// fragment program's load of a spilled render target comes after the
    /// control flow of the stores and loads before it).
    pub levels: HashMap<(bool, usize), u64>,
    /// The trace, and the position of each instruction by its part and
    /// offset, for the constants the translation asks it for.
    trace: Option<Trace>,
    positions: HashMap<(bool, usize), usize>,
}

impl Found {
    /// Whether the program takes a descriptor at an offset that it
    /// computes: a draw or a launch of it runs the probe first (GZ24,
    /// GZ28v).
    pub fn has_computed(&self) -> bool {
        !self.computed.is_empty()
            || !self.computed_slots.is_empty()
            || !self.computed_pbes.is_empty()
    }

    /// Whether the state slot `slot` (a sampler's when `sampler`) is
    /// filled at an offset the preamble computes (GZ28v).
    pub fn computed_slot(&self, sampler: bool, slot: u32) -> bool {
        self.computed_slots.contains_key(&(sampler, slot))
    }

    /// Whether the `imgw` `ins` of its part takes its PBE descriptor at an
    /// offset the program computes: from the heap (GZ31z), or through a
    /// state slot that a state store filled at an offset the preamble
    /// computes (GZ32b).
    pub fn imgw_computed(&self, preamble: bool, ins: &Instr) -> bool {
        let (heap, texture) = (ins.srcs[1], ins.srcs[2]);
        if heap.kind != Kind::None {
            self.computed_pbes.contains_key(&(preamble, ins.offset))
        } else {
            texture.kind == Kind::Ts && self.computed_slot(false, texture.value as u32)
        }
    }

    /// The first instruction that takes a descriptor at a computed offset,
    /// in the order of the code (the preamble first), for a refusal by
    /// name: its part, its offset and its name.
    pub fn first_computed(&self) -> Option<(&'static str, usize, &'static str)> {
        let stores = self.computed_slots.iter().map(|((sampler, _), at)| {
            let op = if *sampler {
                "sampler_state_store"
            } else {
                "tex_state_store"
            };
            ((false, *at), op)
        });
        let samples = self
            .computed
            .iter()
            .map(|((preamble, at), (_, op))| ((!*preamble, *at), op.name()));
        // The key sorts the preamble first.
        let ((main, at), op) = stores.chain(samples).min_by_key(|(k, _)| *k)?;
        Some((if main { "main" } else { "preamble" }, at, op))
    }

    /// Whether the instructions of the main part in `bytes` have the same
    /// descriptors as those `by` bytes on.
    pub fn alike(&self, bytes: std::ops::Range<usize>, by: usize) -> bool {
        fn same(
            of: &HashMap<(bool, usize), impl PartialEq>,
            bytes: &std::ops::Range<usize>,
            by: usize,
        ) -> bool {
            of.is_empty()
                || bytes
                    .clone()
                    .all(|at| of.get(&(false, at)) == of.get(&(false, at + by)))
        }
        same(&self.memory, &bytes, by)
            && same(&self.heap_slots, &bytes, by)
            && same(&self.levels, &bytes, by)
            && same(&self.computed, &bytes, by)
            && same(&self.computed_pbes, &bytes, by)
    }

    /// The value of the halves of `o` where the instruction at `offset` of
    /// its part reads them, when the trace knows it: the translation asks
    /// for a texel offset that control flow hides from its own record.
    pub fn constant(&self, o: &Operand, preamble: bool, offset: usize) -> Option<u64> {
        let pos = *self.positions.get(&(preamble, offset))?;
        self.trace.as_ref()?.value(o, preamble, pos)
    }
}

/// Every descriptor that `program` takes from memory at an offset rung 1
/// knows, in the order the program names them; or why one of them is
/// outside rungs 1 and 2.
pub fn descriptors(program: &Program) -> Result<Vec<Descriptor>, TranslateError> {
    find(program).map(|f| f.descriptors)
}

/// The PBE descriptors that the `imgw`s of `program` take from the heap
/// (GZ16e), each with its slot: those whose base and offset the trace
/// knows. The device reads each and names its image by address at that
/// slot.
pub fn heap_images(program: &Program) -> Result<Vec<HeapImage>, TranslateError> {
    find(program).map(|f| f.heap_images)
}

/// GZ31t: the slots of the images that `program` loads (an `smpi` marked
/// `rw`) in the memory form, at a base and an offset the trace knows: each
/// a slot from [`MEMORY_SLOT`], whose descriptor [`descriptors`] names.
/// Mesa's Vulkan driver loads a storage image or a storage texel buffer of
/// a fragment shader so, in its preamble where the texel is the same for
/// every pixel; the device names each by address, as it does the state
/// slots of GZ28e.
pub fn memory_image_loads(program: &Program) -> Result<Vec<u32>, TranslateError> {
    let found = find(program)?;
    let pre: &[Instr] = program.preamble.as_deref().unwrap_or(&[]);
    let mut out = Vec::new();
    for (preamble, part) in [(true, pre), (false, &program.main[..])] {
        for ins in part {
            if ins.op != Op::Smpi
                || ins.modifier("rw") != Some(1)
                || ins.srcs[0].kind != Kind::Uniform
            {
                continue;
            }
            if let Some(&slot) = found.memory.get(&(preamble, ins.offset))
                && !out.contains(&slot)
            {
                out.push(slot);
            }
        }
    }
    Ok(out)
}

/// GZ32b (V10 of GZ31v): the texture state slots of `program` that a state
/// store fills at an offset the preamble computes (GZ28v). Their
/// descriptors are the keys of the probe and not read before the draw: an
/// `imgw` through one writes the image by address of the key's PBE
/// descriptor, and an image load (`rw`) through one fetches the table's
/// host copy, so the renderer names no image of the slot itself.
pub fn computed_state_slots(program: &Program) -> Result<Vec<u32>, TranslateError> {
    let mut out: Vec<u32> = find(program)?
        .computed_slots
        .keys()
        .filter(|(sampler, _)| !sampler)
        .map(|(_, slot)| *slot)
        .collect();
    out.sort_unstable();
    Ok(out)
}

/// The number of samples of `program` that take a texture at an offset
/// the thread computes (rung 2 of GD18, GZ24), and of state stores at an
/// offset the preamble computes (GZ28v): a draw or a launch of such a
/// program runs its probe first.
pub fn computed_samples(program: &Program) -> Result<usize, TranslateError> {
    find(program).map(|f| f.computed.len() + f.computed_slots.len() + f.computed_pbes.len())
}

/// Whether `op` is a control flow instruction, after which the trace knows
/// nothing new.
fn is_flow(op: Op) -> bool {
    matches!(
        op,
        Op::PopExec
            | Op::IfIcmp
            | Op::ElseIcmp
            | Op::WhileIcmp
            | Op::UpdateExec
            | Op::IfFcmp
            | Op::ElseFcmp
            | Op::WhileFcmp
            | Op::JmpAny
            | Op::JmpNone
            | Op::JmpIncomplete
            | Op::Ret
            | Op::CallReg
            | Op::Call
    )
}

/// A half of a register file: the uniform file is the draw's, and each
/// part has its own general registers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Half {
    Reg { preamble: bool, half: u16 },
    Uniform(u16),
}

fn halves_of(o: &Operand, preamble: bool) -> Vec<Half> {
    match o.kind {
        Kind::Reg => o
            .halves()
            .map(|half| Half::Reg { preamble, half })
            .collect(),
        Kind::Uniform => o.halves().map(Half::Uniform).collect(),
        _ => Vec::new(),
    }
}

/// The halves an instruction writes: its dests, and `r0l` for control flow
/// (the nesting counter).
fn writes(ins: &Instr, preamble: bool) -> Vec<Half> {
    let mut w: Vec<Half> = ins
        .dests
        .iter()
        .flat_map(|d| halves_of(d, preamble))
        .collect();
    if is_flow(ins.op) {
        w.push(Half::Reg { preamble, half: 0 });
    }
    w
}

/// The constants of straight code (see the module's documentation).
///
/// A half is known where an instruction reads it when its last write
/// before that instruction, in the order of the code, is a constant write
/// ahead of the first control flow instruction of its part. Ahead of any
/// control flow every thread runs every instruction, and with no loop the
/// order of the code is the order of every run, so no other write can come
/// between. In a part with a loop a write later in the code can reach an
/// earlier read, so there a half is known only when it is written once.
struct Trace {
    /// The value of each constant write: the half and the position.
    constant: HashMap<(Half, usize), u16>,
    /// The positions of the writes of each half, in order.
    writes: HashMap<Half, Vec<usize>>,
    /// The parts (whether the preamble) that hold a loop.
    loops: Vec<bool>,
}

impl Trace {
    fn new(parts: &[(bool, &[Instr])]) -> Trace {
        let mut t = Trace {
            constant: HashMap::new(),
            writes: HashMap::new(),
            loops: Vec::new(),
        };
        let mut pos = 0;
        for (pre, part) in parts {
            if part
                .iter()
                .any(|i| matches!(i.op, Op::JmpAny | Op::WhileIcmp | Op::WhileFcmp))
            {
                t.loops.push(*pre);
            }
            for ins in *part {
                for h in writes(ins, *pre) {
                    t.writes.entry(h).or_default().push(pos);
                }
                pos += 1;
            }
        }
        let mut pos = 0;
        for (pre, part) in parts {
            let mut straight = true;
            for ins in *part {
                if is_flow(ins.op) {
                    straight = false;
                }
                if straight {
                    t.step(ins, *pre, pos);
                }
                pos += 1;
            }
        }
        t
    }

    /// The value of one half where position `pos` reads it.
    fn half(&self, h: Half, pos: usize) -> Option<u16> {
        let writes = self.writes.get(&h)?;
        let last = *writes.iter().rev().find(|w| **w < pos)?;
        if let Half::Reg { preamble, .. } = h
            && self.loops.contains(&preamble)
            && writes.len() != 1
        {
            return None;
        }
        self.constant.get(&(h, last)).copied()
    }

    /// The value of the halves of `o` as one number, at position `pos`.
    fn value(&self, o: &Operand, preamble: bool, pos: usize) -> Option<u64> {
        if o.kind == Kind::Imm {
            return Some(o.value as u64);
        }
        if o.abs || o.neg || o.sat || o.sx {
            return None;
        }
        let hs = halves_of(o, preamble);
        if hs.is_empty() {
            return None;
        }
        let mut v = 0u64;
        for (i, h) in hs.iter().enumerate() {
            v |= u64::from(self.half(*h, pos)?) << (16 * i);
        }
        Some(v)
    }

    fn step(&mut self, ins: &Instr, preamble: bool, pos: usize) {
        let value = match ins.op {
            Op::Ldimm16 | Op::Ldimm32 => ins.immediate("imm"),
            Op::Mov | Op::UniformStore => {
                let (d, s) = (ins.dests[0], ins.srcs[0]);
                if s.kind != Kind::Imm && s.halves().count() != d.halves().count() {
                    None
                } else {
                    self.value(&s, preamble, pos)
                }
            }
            _ => None,
        };
        let Some(value) = value else { return };
        for (i, h) in halves_of(&ins.dests[0], preamble).into_iter().enumerate() {
            self.constant.insert((h, pos), (value >> (16 * i)) as u16);
        }
    }

    /// Whether the program writes any half of the uniform pair `base`.
    fn writes_uniform(&self, base: &Operand) -> bool {
        halves_of(base, false)
            .iter()
            .any(|h| self.writes.contains_key(h))
    }
}

/// The value of the register `o` that the instruction at index `at` of
/// `part` (position `here`) reads, when its last write in the order of the
/// code is a constant one (`ldimm`, or a `mov` of an operand the trace
/// knows) that every thread running the read has run (GZ26b3): no loop
/// holds the read and not the write, no loop turns back or tests a break
/// between them (GZ26b4), and between them the control flow only opens
/// blocks (`if`) and closes no more than it opened, with no `else` of the
/// write's own block. Mesa's spilled render targets take the offset of
/// their PBE descriptor so, from an `ldimm` or a `mov` of a uniform the
/// preamble filled, before or inside the `if` of the store's bounds check
/// and after the stores of earlier targets.
fn constant_in_reach(
    trace: &Trace,
    part: &[Instr],
    at: usize,
    here: usize,
    preamble: bool,
    o: &Operand,
) -> Option<u64> {
    if o.kind != Kind::Reg || o.abs || o.neg || o.sat || o.sx {
        return None;
    }
    let want = halves_of(o, preamble);
    // The last write of the register before the read.
    let w = (0..at)
        .rev()
        .find(|&k| writes(&part[k], preamble).iter().any(|h| want.contains(h)))?;
    let ins = &part[w];
    if is_flow(ins.op) {
        return None;
    }
    // GZ26b4: a loop whose body holds the read and not the write. Its body
    // starts at the target of the backward `jmp_any` that closes it (GX6,
    // `flow.rs`), and no instruction marks that start: a target after the
    // write and at or before the read means that a later pass reads what
    // the body wrote, not the write's value.
    let (from, to) = (ins.offset as i64, part[at].offset as i64);
    if part.iter().any(|j| {
        j.op == Op::JmpAny && {
            let t = super::flow::jump_target(j);
            from < t && t <= to
        }
    }) {
        return None;
    }
    // From the write to the read the levels the control flow opens (an
    // `if`'s `nest`) are never fewer than it closes (a `pop_exec`'s), and
    // no `else` turns the write's own level.
    let mut open: i64 = 0;
    for between in &part[w + 1..at] {
        // GZ26b4: in a part with a loop (Mesa's multisampled background and
        // fragment programs run one over the samples) the write reaches the
        // read in the same pass of a loop that holds both when no back edge
        // (`jmp_any`) and no break or continue test (`while`) comes between
        // them. A `jmp_none` is always forward and skips only code no
        // thread runs.
        if matches!(between.op, Op::JmpAny | Op::WhileIcmp | Op::WhileFcmp) {
            return None;
        }
        let nest = i64::try_from(between.immediate("nest").unwrap_or(0)).unwrap_or(0);
        match between.op {
            Op::IfIcmp | Op::IfFcmp | Op::PopExec if nest == 0 => return None,
            Op::IfIcmp | Op::IfFcmp => open += nest,
            Op::PopExec => open -= nest,
            Op::ElseIcmp | Op::ElseFcmp if open == 0 => return None,
            Op::UpdateExec => return None,
            _ => {}
        }
        if open < 0 {
            return None;
        }
    }
    let (d, s) = (ins.dests.first()?, ins.srcs.first());
    if halves_of(d, preamble) != want {
        return None;
    }
    let back = at - w;
    match ins.op {
        Op::Ldimm16 | Op::Ldimm32 => ins.immediate("imm"),
        Op::Mov => {
            let s = s?;
            if s.kind != Kind::Imm && s.halves().count() != d.halves().count() {
                return None;
            }
            trace.value(s, preamble, here - back)
        }
        _ => None,
    }
}

pub(super) fn find(program: &Program) -> Result<Found, TranslateError> {
    let pre: &[Instr] = program.preamble.as_deref().unwrap_or(&[]);
    let parts: [(bool, &[Instr]); 2] = [(true, pre), (false, &program.main)];
    let trace = Trace::new(&parts);
    let mut found = Found::default();
    let mut slots: HashMap<(DescriptorKind, u32), Descriptor> = HashMap::new();
    let mut memory: HashMap<(u16, u32), u32> = HashMap::new();
    let mut heap: HashMap<(u16, u32), u32> = HashMap::new();
    let mut pos = 0;
    for (preamble, part) in parts {
        let name = if preamble { "preamble" } else { "main" };
        for (at, ins) in part.iter().enumerate() {
            let here = pos;
            pos += 1;
            found.positions.insert((preamble, ins.offset), here);
            let bad = |why: String| TranslateError {
                part: name,
                offset: ins.offset,
                op: ins.op.name(),
                why,
            };
            if matches!(ins.op, Op::Smpf | Op::Smpi)
                && ins.modifier("rw") == Some(1)
                && let Some(level) = ins.srcs.get(4).and_then(|lod| {
                    trace
                        .value(lod, preamble, here)
                        .or_else(|| constant_in_reach(&trace, part, at, here, preamble, lod))
                })
            {
                found.levels.insert((preamble, ins.offset), level);
            }
            if ins.op == Op::Imgw && ins.srcs[1].kind != Kind::None {
                // GZ16e: a base the program writes, or an offset the trace
                // does not know, is left for the `imgw` to refuse.
                let base = ins.srcs[1];
                let base_known =
                    base.kind == Kind::Uniform && base.size == 64 && !trace.writes_uniform(&base);
                let known = if base_known {
                    trace
                        .value(&ins.srcs[2], preamble, here)
                        .or_else(|| {
                            constant_in_reach(&trace, part, at, here, preamble, &ins.srcs[2])
                        })
                        .and_then(|v| u32::try_from(v).ok())
                } else {
                    None
                };
                if let Some(offset) = known {
                    let key = (base.value as u16, offset);
                    let next = HEAP_IMAGE_SLOT + heap.len() as u32;
                    let s = *heap.entry(key).or_insert(next);
                    if s - HEAP_IMAGE_SLOT >= MAX_HEAP_IMAGES {
                        return Err(bad(format!(
                            "more than {MAX_HEAP_IMAGES} PBE descriptors from the heap"
                        )));
                    }
                    if s == next {
                        found.heap_images.push(HeapImage {
                            base: key.0,
                            offset,
                            slot: s,
                        });
                    }
                    found.heap_slots.insert((preamble, ins.offset), s);
                } else if base_known && matches!(ins.srcs[2].kind, Kind::Reg | Kind::Uniform) {
                    // GZ31z (U3 of GZ31t): an offset the program computes
                    // (`descriptorset_random`'s preamble computes it into a
                    // uniform) takes the probe and the image by address of
                    // each key it puts (`computed.rs`).
                    found
                        .computed_pbes
                        .insert((preamble, ins.offset), base.value as u16);
                }
                continue;
            }
            let (kind, slot, base, offset) = match ins.op {
                Op::TexStateStore | Op::SamplerStateStore => {
                    if !preamble {
                        return Err(bad("a state store outside the preamble".into()));
                    }
                    let kind = if ins.op == Op::TexStateStore {
                        DescriptorKind::Texture
                    } else {
                        DescriptorKind::Sampler
                    };
                    (
                        kind,
                        Some(ins.dests[0].value as u32),
                        ins.srcs[0],
                        ins.srcs[1],
                    )
                }
                Op::Smpf | Op::Smpi if ins.srcs[0].kind == Kind::Uniform => {
                    (DescriptorKind::Texture, None, ins.srcs[0], ins.srcs[1])
                }
                _ => continue,
            };
            if base.kind != Kind::Uniform || base.size != 64 {
                return Err(bad("a descriptor base that is not a uniform pair".into()));
            }
            // G2558 (card #3640): 13.5 samples a texture of an argument buffer
            // at the address that the preamble adds up. The main part writes no
            // uniform, so it has the value that the preamble left.
            let written = trace.writes_uniform(&base);
            if written && (preamble || slot.is_some()) {
                return Err(bad(format!(
                    "a descriptor base in u{}, which the program writes",
                    base.value >> 1
                )));
            }
            // F1 of GZ26b3 for a sample too (GZ26b4): the offset of the
            // texture descriptor of a spilled render target that a blend
            // loads is an `ldimm` after the control flow of the stores
            // before it.
            let known = trace.value(&offset, preamble, here).or_else(|| {
                (slot.is_none())
                    .then(|| constant_in_reach(&trace, part, at, here, preamble, &offset))
                    .flatten()
            });
            let offset = match known {
                Some(v) => v,
                None if written => {
                    return Err(bad(format!(
                        "a descriptor at an offset that the program computes, from a base in u{} that it writes",
                        base.value >> 1
                    )));
                }
                // A texture sampled at an offset that the thread computes
                // is rung 2 (GZ24, [`super::computed`]): the main part
                // takes it from the table of the draw. GZ31s: so does a
                // sample of the preamble at an offset the preamble
                // computes (`smpi` of a texel buffer, `smpf`), which the
                // translated preamble runs in each thread.
                None if slot.is_none() => {
                    found
                        .computed
                        .insert((preamble, ins.offset), (base.value as u16, ins.op));
                    continue;
                }
                // GZ28v: a state store whose offset the preamble computes
                // (class B of GZ21) keeps its key, and the samples of its
                // slot take the table of rung 2 too.
                None if slot.is_some() && matches!(offset.kind, Kind::Reg | Kind::Uniform) => {
                    let s = slot.expect("checked");
                    let sampler = kind == DescriptorKind::Sampler;
                    if slots.contains_key(&(kind, s))
                        || found.computed_slots.contains_key(&(sampler, s))
                    {
                        return Err(bad(format!("two descriptors for the {kind:?} slot {s}")));
                    }
                    found.computed_slots.insert((sampler, s), ins.offset);
                    continue;
                }
                None => {
                    return Err(bad(
                        "a descriptor offset that the preamble computes, which no rung of GD18 takes yet"
                            .into(),
                    ));
                }
            };
            let offset = u32::try_from(offset)
                .map_err(|_| bad("a descriptor offset past 32 bits".into()))?;
            let base = base.value as u16;
            let slot = match slot {
                Some(s) => s,
                None => {
                    let next = MEMORY_SLOT + memory.len() as u32;
                    let s = *memory.entry((base, offset)).or_insert(next);
                    if s - MEMORY_SLOT >= MAX_MEMORY_TEXTURES {
                        return Err(bad(format!(
                            "more than {MAX_MEMORY_TEXTURES} textures in the memory form"
                        )));
                    }
                    found.memory.insert((preamble, ins.offset), s);
                    s
                }
            };
            let d = Descriptor {
                kind,
                slot,
                base,
                offset,
                written,
            };
            if found
                .computed_slots
                .contains_key(&(kind == DescriptorKind::Sampler, slot))
            {
                return Err(bad(format!("two descriptors for the {kind:?} slot {slot}")));
            }
            match slots.get(&(kind, slot)) {
                Some(known) if *known != d => {
                    return Err(bad(format!("two descriptors for the {kind:?} slot {slot}")));
                }
                Some(_) => {}
                None => {
                    slots.insert((kind, slot), d);
                    found.descriptors.push(d);
                }
            }
        }
    }
    found.trace = Some(trace);
    Ok(found)
}

/// GD38 of GS1 (GZ33w): which keys of a program at computed offsets depend
/// on a value that the probe does not make real.
///
/// The probe gives zero for a sample or an image load whose descriptor is
/// at a computed offset, and for the old value of an atomic. A key whose
/// offset is computed from such a value is not the real draw's key: rung
/// 3 of GD18 for a texel, rung 4 for an atomic. The trace never decides a
/// picture, only the name and the cost of a refusal: a program wrongly
/// called dependent would run one probe pass more, one wrongly called not
/// dependent is drawn as today.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Dependence {
    /// The places at computed offsets on a chain (rung 3): each whose
    /// offset a texel taken at a computed offset feeds, and each whose
    /// texel feeds one. An upper bound of the links of the chain; 0 when
    /// the program is not dependent.
    pub places: u32,
    /// The places whose offset an atomic's result feeds (rung 4).
    pub atomic: u32,
    /// A place of the chain is in a part with a loop: one place may then be
    /// many links, and `places` is no bound of the chain.
    pub looped: bool,
}

impl Dependence {
    /// Whether a key of the program depends on a value the probe makes
    /// zero.
    pub fn dependent(&self) -> bool {
        self.places != 0 || self.atomic != 0
    }

    /// The two of one draw: its vertex and fragment programs.
    pub fn and(self, other: Dependence) -> Dependence {
        Dependence {
            places: self.places + other.places,
            atomic: self.atomic + other.atomic,
            looped: self.looped || other.looped,
        }
    }

    /// The name of the rung, for a refusal or a line of the log.
    pub fn name(&self) -> String {
        let mut out = String::new();
        if self.places != 0 {
            out = format!(
                "rung 3 of GD18 (GD38: a descriptor offset computed from a texel taken at a computed offset, {} dependent place(s){})",
                self.places,
                if self.looped { ", in a loop" } else { "" }
            );
        }
        if self.atomic != 0 {
            if !out.is_empty() {
                out.push_str(" and ");
            }
            out.push_str(&format!(
                "rung 4 of GD18 (GD38: a descriptor offset computed from an atomic's result, {} place(s))",
                self.atomic
            ));
        }
        out
    }
}

/// A set of what a value depends on: bit 0 an atomic's result, bit `1 + i`
/// the texel of the place `i` at a computed offset.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Marks(Vec<u64>);

impl Marks {
    const ATOMIC: usize = 0;

    fn set(&mut self, bit: usize) {
        if self.0.len() <= bit / 64 {
            self.0.resize(bit / 64 + 1, 0);
        }
        self.0[bit / 64] |= 1 << (bit % 64);
    }

    fn has(&self, bit: usize) -> bool {
        self.0
            .get(bit / 64)
            .is_some_and(|w| w & (1 << (bit % 64)) != 0)
    }

    /// Adds `other`; whether that changed the set.
    fn add(&mut self, other: &Marks) -> bool {
        if self.0.len() < other.0.len() {
            self.0.resize(other.0.len(), 0);
        }
        let mut changed = false;
        for (w, o) in self.0.iter_mut().zip(&other.0) {
            changed |= *w | o != *w;
            *w |= o;
        }
        changed
    }

    fn texels(&self) -> impl Iterator<Item = usize> + '_ {
        (1..self.0.len() * 64)
            .filter(|b| self.has(*b))
            .map(|b| b - 1)
    }

    fn any_texel(&self) -> bool {
        self.texels().next().is_some()
    }
}

/// The most passes over a part with a loop: the marks only grow, and past
/// this the trace keeps what it has (a program called not dependent is
/// drawn as today).
const MAX_TRACE_PASSES: usize = 64;

/// GD38 (GZ33w): the [`Dependence`] of `program`, or why
/// [`descriptors`] refuses it.
///
/// The sources are the results of the samples and image loads at a
/// computed offset (directly, or through a state slot that a store at a
/// computed offset filled) and of the atomics. A half written from a
/// marked half is marked, a load from memory takes the marks of every
/// store before it, a branch on a marked half marks every write and key
/// after it in its part, and a uniform the preamble writes carries its
/// marks into the main part. Straight code before the first control flow
/// of a part without a loop replaces the marks of a half; after it, and in
/// a part with a loop, which is traced again until nothing changes, marks
/// are only added.
pub fn dependent_keys(program: &Program) -> Result<Dependence, TranslateError> {
    let found = find(program)?;
    Ok(trace_dependence(program, &found))
}

fn trace_dependence(program: &Program, found: &Found) -> Dependence {
    if !found.has_computed() {
        return Dependence::default();
    }
    let pre: &[Instr] = program.preamble.as_deref().unwrap_or(&[]);
    let parts: [(bool, &[Instr]); 2] = [(true, pre), (false, &program.main)];
    // The places at computed offsets, by the part and offset of the
    // instruction, with the source that holds the offset.
    let mut places: HashMap<(bool, usize), (usize, usize)> = HashMap::new();
    let mut place = |at: (bool, usize), src: usize| {
        let n = places.len();
        places.entry(at).or_insert((n, src));
    };
    let mut keys: Vec<_> = found.computed.keys().copied().collect();
    keys.sort_unstable();
    for at in keys {
        place(at, 1);
    }
    let mut stores: Vec<_> = found.computed_slots.values().copied().collect();
    stores.sort_unstable();
    for at in stores {
        place((true, at), 1);
    }
    let mut pbes: Vec<_> = found.computed_pbes.keys().copied().collect();
    pbes.sort_unstable();
    for at in pbes {
        place(at, 2);
    }
    // The place whose texel an instruction gives, if any.
    let source = |preamble: bool, ins: &Instr| -> Option<usize> {
        if !matches!(ins.op, Op::Smpf | Op::Smpi) {
            return None;
        }
        if let Some((id, _)) = places.get(&(preamble, ins.offset))
            && found.computed.contains_key(&(preamble, ins.offset))
        {
            return Some(*id);
        }
        let slot = |sampler: bool, o: &Operand| {
            found
                .computed_slots
                .get(&(sampler, o.value as u32))
                .and_then(|at| places.get(&(true, *at)))
                .map(|(id, _)| *id)
        };
        match (ins.srcs[1].kind, ins.srcs.get(2).map(|s| s.kind)) {
            (Kind::Ts, _) if ins.srcs[0].kind == Kind::None => slot(false, &ins.srcs[1]),
            _ => None,
        }
        .or_else(|| match ins.srcs.get(2) {
            Some(s) if s.kind == Kind::Ss => slot(true, s),
            _ => None,
        })
    };
    let mut halves: HashMap<Half, Marks> = HashMap::new();
    let mut memory = Marks::default();
    let mut at_place: Vec<Marks> = vec![Marks::default(); places.len()];
    let mut in_loop = vec![false; places.len()];
    for (preamble, part) in parts {
        let looped = part
            .iter()
            .any(|i| matches!(i.op, Op::JmpAny | Op::WhileIcmp | Op::WhileFcmp));
        if looped {
            for ((pre, _), (id, _)) in &places {
                if *pre == preamble {
                    in_loop[*id] = true;
                }
            }
        }
        let mut control = Marks::default();
        for _ in 0..MAX_TRACE_PASSES {
            let mut changed = false;
            let mut straight = !looped;
            for ins in part {
                let mut m = Marks::default();
                for s in &ins.srcs {
                    for h in halves_of(s, preamble) {
                        if let Some(v) = halves.get(&h) {
                            m.add(v);
                        }
                    }
                }
                if is_flow(ins.op) {
                    straight = false;
                    changed |= control.add(&m);
                    continue;
                }
                m.add(&control);
                if let Some((id, src)) = places.get(&(preamble, ins.offset)) {
                    let mut o = control.clone();
                    for h in ins
                        .srcs
                        .get(*src)
                        .map_or(Vec::new(), |s| halves_of(s, preamble))
                    {
                        if let Some(v) = halves.get(&h) {
                            o.add(v);
                        }
                    }
                    changed |= at_place[*id].add(&o);
                }
                match ins.op {
                    Op::Load | Op::Lload | Op::StackLoad | Op::LdTile => {
                        m.add(&memory);
                    }
                    Op::Store
                    | Op::Lstore
                    | Op::StackStore
                    | Op::StTile
                    | Op::Imgw
                    | Op::Imgwblk => {
                        changed |= memory.add(&m);
                    }
                    Op::Atomic | Op::Latomic => {
                        changed |= memory.add(&m);
                        m.set(Marks::ATOMIC);
                    }
                    _ => {}
                }
                if let Some(id) = source(preamble, ins) {
                    m.set(1 + id);
                }
                for d in &ins.dests {
                    for h in halves_of(d, preamble) {
                        if straight {
                            halves.insert(h, m.clone());
                        } else {
                            changed |= halves.entry(h).or_default().add(&m);
                        }
                    }
                }
            }
            if !looped || !changed {
                break;
            }
        }
    }
    let mut chain = vec![false; at_place.len()];
    let mut atomic = 0;
    for (id, m) in at_place.iter().enumerate() {
        if m.has(Marks::ATOMIC) {
            atomic += 1;
        }
        if m.any_texel() {
            chain[id] = true;
            for t in m.texels() {
                if let Some(c) = chain.get_mut(t) {
                    *c = true;
                }
            }
        }
    }
    Dependence {
        places: chain.iter().filter(|c| **c).count() as u32,
        atomic,
        looped: chain.iter().zip(&in_loop).any(|(c, l)| *c && *l),
    }
}

/// The number of samplers the module's heap array holds, and whether they
/// are the bound sampler state slots (GZ24: a job with no heap, whose words
/// bind samplers), or why a sampler in a register cannot be taken.
pub(super) fn heap_size(bindings: &Bindings) -> Result<(u32, bool), String> {
    match bindings.heap_samplers {
        0 if bindings.bound_samplers > 0 => match bindings.bound_samplers {
            n if n > MAX_HEAP_SAMPLERS => Err(format!(
                "{n} bound sampler slots, past the {MAX_HEAP_SAMPLERS} the model binds"
            )),
            n => Ok((n, true)),
        },
        0 => Err("a sampler from the heap, and the job names no sampler heap".into()),
        n if n > MAX_HEAP_SAMPLERS => Err(format!(
            "a sampler heap of {n} samplers, past the {MAX_HEAP_SAMPLERS} the model binds"
        )),
        n => Ok((n, false)),
    }
}

#[cfg(test)]
#[path = "bindless_tests.rs"]
mod tests;
