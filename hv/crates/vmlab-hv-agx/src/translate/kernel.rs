//! The kernel half of GP-c (GZ14b, `GZ14-REPORT.md` S2): GP-f steps 1 and
//! 5 for a compute kernel without barriers, as Mesa's compiler writes it.
//!
//! - **The entry** is a `GLCompute` entry point with the kernel's local
//!   size, which the CDM launch names (GF21) and the renderer makes a
//!   pipeline of (GD10). One AGX thread is one host invocation.
//! - **The special registers of GF23** that a kernel without subgroups
//!   reads: `thread_in_grid` is `GlobalInvocationId`, `threadgroup_in_grid`
//!   `WorkgroupId`, `thread_in_threadgroup` `LocalInvocationId`,
//!   `thread_index_in_threadgroup` `LocalInvocationIndex`, and
//!   `threads_per_threadgroup` the local size, a constant of the module,
//!   as is `dispatch_threads_per_threadgroup` (G2550).
//!   Mesa's compiler reads these for the five compute system values of NIR
//!   (`agx_compile.c`, `agx_load_compute_dimension`). The subgroup and
//!   quad registers are GZ17's (GD13), and the rest have no meaning in a
//!   kernel of the host: each is refused by name.
//! - **The guard of the global size.** The CDM launch counts its global
//!   size in threads, and the GPU runs no thread past it (GF21). The host
//!   runs whole groups, so the module returns at its start in an
//!   invocation whose `GlobalInvocationId` is past the global size on any
//!   axis. The global size is in the push constants after the address
//!   table's two addresses ([`PUSH_GLOBAL`]), so one pipeline serves every
//!   launch of the kernel and local size (GD7). The return comes before the
//!   preamble, which writes only uniform registers. A kernel with a barrier
//!   needs every invocation of its group at the barrier, so GZ15 changes the
//!   return into a flag.
//! - **`store`** (slice 5, GF14, GD4): the address is formed as `load`
//!   forms it, and each 32-bit component of the mask is written through
//!   the address table of GD4. A store to an address that maps nothing, or
//!   that is not a multiple of four, writes nothing: it is a selection
//!   around the write, where a `load` reads the zero bytes with no branch.
//!   An `i8` or `i16` store (GZ17c) is a part of a word that another
//!   invocation may write at the same time, so it is two atomics on its
//!   word in device scope, as `lstore` writes local memory: an AND that
//!   clears the element's bits and an OR that sets them. An element that
//!   is not a multiple of its size writes nothing. A converting format is
//!   refused by name.
//! - **The budget of a thread's steps** (#1882). A launch of one thread
//!   that loops, such as dEQP's `commonPrograms` copy, cannot be split into
//!   parts, and one that held the host's queue past amdgpu's 2 s lost the
//!   device. At the end of each pass through a loop a thread adds the
//!   pass's steps (`flow::steps`) to its count; past the budget in the push
//!   constants ([`PUSH_BUDGET`]) it becomes inactive for the rest of the
//!   program, so it leaves every loop and writes nothing more, and it sets
//!   the status word at [`PUSH_STATUS`], by which the renderer refuses the
//!   job by name. Inside a loop, each access keeps the page it found last,
//!   in one of a few places the accesses share (`vertex.rs`,
//!   `device_address`, #1915).

use super::{Stage, Tx, alu::u64_type, live::Halves};
use crate::isa::{Instr, Kind, Operand, enum_name};
use crate::spirv::{Id, Type, op, u32_type};

/// The push constants of a kernel: the address table's two device
/// addresses (as for a vertex program), then the global size of the launch
/// in threads, one 64-bit word an axis.
pub const PUSH_GLOBAL: u32 = 16;
/// #1882: after the global size, the steps a thread may take in one
/// submission, then the device address of the word a thread that takes
/// more sets to 1 ([`OVERRUN`]); a status address of 0 has nothing set.
pub const PUSH_BUDGET: u32 = 40;
pub const PUSH_STATUS: u32 = 48;
/// #1912: after the status word, the device address of the save area of
/// the launch, one record of [`Interface::resume_bytes`](super::Interface)
/// a thread by its place in the grid (0: no thread saves, and one past its
/// budget is refused as before), then a word that is not 0 when the
/// submission resumes the threads the one before it saved.
/// GZ28v: then the two words of a computed texture
/// ([`PUSH_KERNEL_LOOKUP`](super::PUSH_KERNEL_LOOKUP) and
/// [`PUSH_KERNEL_PROBE`](super::PUSH_KERNEL_PROBE)), which a kernel
/// without one leaves unread.
pub const PUSH_SAVE: u32 = 56;
pub const PUSH_RESUME: u32 = 64;
/// GZ28y: after the two words of a computed texture, the first thread
/// group of the part of the launch that the submission runs, one 64-bit
/// word an axis. The host dispatches each part from group 0 and the
/// kernel adds this base to `WorkgroupId`, and the base times the local
/// size to `GlobalInvocationId`: so a launch of more thread groups on an
/// axis than the host's `maxComputeWorkGroupCount` runs in parts of at
/// most that many, which `vkCmdDispatchBase` cannot do, as its base
/// counts toward the same limit (VUID-vkCmdDispatchBase-groupCountX-00421).
pub const PUSH_GROUP_BASE: u32 = 88;
/// Card #3010: after the first group, the word of `written.rs`
/// ([`PUSH_WRITTEN`](super::PUSH_WRITTEN)).
pub const KERNEL_PUSH_BYTES: u32 = super::PUSH_WRITTEN + 8;

/// The status word of a thread past its budget, and (card #3483) of a
/// kernel's thread that calls a function through a register which the launch's
/// probe did not show.
pub const OVERRUN: u32 = 1;
pub const UNCALLED: u32 = 2;

/// #1912: the byte of the status word's buffer that a thread which saved
/// itself sets to 1, so that the host submits the launch again.
pub const STATUS_SAVED: u64 = 4;
/// G2054 (card #3484): the byte of the status word's buffer that a thread
/// which writes a block at a level its image does not have sets to 1, by
/// which the renderer refuses the job.
pub const STATUS_LEVEL: u64 = 8;
/// The value of that word after a thread wrote a block at a tile offset where
/// its kernel stores none (G2561, card #3640).
pub const LEVEL_STATUS_BLOCK: u32 = 2;
/// G2559 (card #3640): the byte of the status word's buffer that a kernel's
/// thread sets to the number of a texture that it took from a register and that
/// names no texture of the kind it samples, plus 1, as
/// [`DRAW_STATUS_TEXTURE`] of a draw.
pub const STATUS_TEXTURE: u64 = 12;
/// #1912: a thread's record in the save area, in 32-bit words: whether it
/// saved itself ([`SAVED`]), the loop it continues in, by its order in the
/// main part, then its registers and its uniform registers, two halves a
/// word.
pub const RECORD_HEADER_WORDS: u32 = 2;
pub const SAVED: u32 = 1;

/// #1889: the push words of a vertex or fragment shader of a draw that
/// counts its steps ([`Bindings::count_steps`](super::Bindings) and a loop):
/// after the address table, the zero bytes and the two words of a computed
/// texture ([`COMPUTED_PUSH_BYTES`](super::COMPUTED_PUSH_BYTES)), the steps
/// a thread may take in one submission and the device address of the word
/// a thread that takes more sets to 1.
pub const PUSH_DRAW_BUDGET: u32 = 32;
pub const PUSH_DRAW_STATUS: u32 = 40;
pub const STEPS_PUSH_BYTES: u32 = 48;

/// #1908: the steps of all the threads of a render, counted where the
/// status word is. A fragment shader runs once a pixel for each primitive
/// that covers it, so the host cannot know a render's invocations before
/// it runs, and a share of the render's budget for each thread does not
/// bound the render (overdraw). So a draw's thread also adds its steps to
/// the 32-bit count at byte [`DRAW_STATUS_COUNT`] of the status word's
/// buffer, in chunks of `1 << RENDER_CHUNK_SHIFT` steps, at the end of a pass
/// through a loop: when its own count reached the next power of two of chunks,
/// and from [`RENDER_REPORT_CHUNKS`] on each time it reached so many more.
/// When the count passes the limit in chunks the host writes at byte
/// [`DRAW_STATUS_LIMIT`], the thread stops as one past its own budget does.
/// The steps a thread takes past its last report are not counted: less
/// than a chunk, which is the cost of a short shader with no loop, or fewer
/// than it reported, and fewer than [`RENDER_REPORT_CHUNKS`] chunks. So the
/// steps of a render are at most twice its count and a chunk for each
/// invocation.
///
/// #1916: the count cannot wrap. A thread whose add carries the 32-bit
/// count past `u32::MAX` adds one to the word at byte
/// [`DRAW_STATUS_CARRY`], so that the two words are one 64-bit count
/// (the carry the high half), and is past. A thread that finds the carry
/// set after its own add is past too, whatever the low half holds, so a
/// render of 2^32 chunks and more stops as one past its limit does.
pub const RENDER_CHUNK_SHIFT: u32 = 8;

/// The most chunks between two reports of a thread, a power of two. All the
/// threads of a render report to one word, so the device takes the reports one
/// after the other: with one at each chunk they were a third of the time of the
/// language window of 27.3.1, and nearly all of it on a card that has the word
/// at the other end of a bus (G1611 and G2491, card #3598).
pub const RENDER_REPORT_CHUNKS: u32 = 16;
pub const DRAW_STATUS_COUNT: u64 = 4;
pub const DRAW_STATUS_LIMIT: u64 = 8;
pub const DRAW_STATUS_CARRY: u64 = 12;
/// GD30 of GZ32l (design row GZ31t): the most chunks one thread of the
/// render has reached, a 32-bit word that each thread raises to its own
/// count of chunks by an atomic maximum beside its add to the count, where
/// that is more. The host sizes the next part of a render in parts from it.
pub const DRAW_STATUS_MOST: u64 = 16;
/// N3 of GZ33o (#2254): the largest point size a vertex thread of a
/// draw wrote past the host's largest point, as the bits of the float (an
/// atomic maximum: a larger positive float has larger bits), 0 for none,
/// and the host's largest point that it compares with, a float the host
/// writes ([`Interface::checks_point_size`](super::Interface)). The host
/// clamps a larger point without a word, so the renderer refuses the draw
/// by name instead.
pub const DRAW_STATUS_POINT: u64 = 20;
pub const DRAW_STATUS_POINT_LIMIT: u64 = 24;
/// G2031 (card #3522): the number of a texture that a thread took from a
/// register and that names no texture of the kind it samples, plus 1; 0 for
/// none. The renderer refuses the render by it.
pub const DRAW_STATUS_TEXTURE: u64 = 28;
/// G2210 (card #3571): the address of a function that a fragment thread called
/// through a register and that the probe of its draw did not show, with bit 0
/// set, which the address of no function has; 0 for none. The renderer
/// refuses the render by it.
pub const DRAW_STATUS_CALL: u64 = 32;
/// The bytes of the status word's buffer of a draw that counts its steps.
pub const DRAW_STATUS_BYTES: u64 = 40;

/// The `r0l` of a thread that took more steps than its budget: so many
/// pops from active that no `pop_exec`, `else` or `while` of one pass
/// through a loop makes it active again, and it is set again at the end of
/// each pass (#1882).
const OVERRUN_R0L: u16 = 0x4000;

const BUILTIN_WORKGROUP_ID: u32 = 26;
const BUILTIN_LOCAL_INVOCATION_ID: u32 = 27;
const BUILTIN_LOCAL_INVOCATION_INDEX: u32 = 29;
const SC_PHYSICAL_STORAGE_BUFFER: u32 = 5349;
/// GZ13's F1: a word reached by address in a kernel is `Volatile`, so that
/// another thread's store is seen after a barrier.
pub(super) const MEMORY_ACCESS_VOLATILE_ALIGNED: u32 = 1 | 2;
const OP_CONVERT_U_TO_PTR: u16 = 120;
const OP_ATOMIC_AND: u16 = 240;
const OP_ATOMIC_OR: u16 = 241;
const OP_ATOMIC_I_ADD: u16 = 234;
const OP_ATOMIC_U_MAX: u16 = 239;
/// A load's memory operand: `Aligned`, without `Volatile`.
const MEMORY_ACCESS_ALIGNED: u32 = 2;
const SCOPE_DEVICE: u32 = 1;

/// The input variables of a kernel, made when first read.
#[derive(Default)]
pub(super) struct KernelState {
    workgroup: Option<Id>,
    local_id: Option<Id>,
    index: Option<Id>,
    /// The flag of the guard in a kernel with a barrier (GZ15).
    pub(super) active: Option<Id>,
    /// The work group array of local memory (GZ15).
    pub(super) local: Option<Id>,
    /// The hidden array of the exchanges of GD13 (GZ17).
    pub(super) slots: Option<Id>,
    /// The work group array of each block of an imageblock, by tile
    /// offset, and the class of its texels (GZ18c, `block.rs`).
    pub(super) blocks: std::collections::BTreeMap<u32, (Id, super::Class)>,
    /// The format of the `st_tile`s of each block, or `u32::MAX` for a
    /// block of two formats (G2392).
    pub(super) block_formats: std::collections::BTreeMap<u32, u32>,
    /// The `imgwblk` at hand, whose block the group writes (`block.rs`).
    pub(super) together: Option<super::block::Together>,
    /// G71: the samples a thread can reach after it wrote an image
    /// ([`super::flow::late_samples`]).
    pub(super) late_samples: std::collections::HashSet<(bool, usize)>,
    /// The steps the thread has taken in its loops (#1882).
    steps: Option<Id>,
    /// The chunks of steps that a draw's thread has reported so far
    /// ([`RENDER_REPORT_CHUNKS`]), a `Private` variable.
    reported: Option<Id>,
    /// #1912: a kernel whose thread saves itself at the end of a pass
    /// through a loop of its main part and continues in the next
    /// submission.
    pub(super) resume: Option<Resume>,
    /// The loops of the main part met so far, in order (#1912).
    pub(super) next_loop: u32,
    /// The halves of the registers that a thread still reads at the start
    /// of a pass through each loop of the main part ([`super::live`]).
    pub(super) live: Vec<Halves>,
    /// The halves of the registers that the translation of the instruction
    /// at hand has loaded and stored, to check [`super::live`] against.
    pub(super) loaded: Halves,
    pub(super) stored: Halves,
    /// The flag that the thread set last for each image of
    /// [`Interface::recorded`](super::Interface) (card #3010).
    pub(super) last_flag: Vec<Id>,
}

/// The variables of a kernel whose threads save themselves (#1912).
#[derive(Clone, Copy)]
pub(super) struct Resume {
    /// The device address of the thread's record.
    pub(super) record: Id,
    /// The way back of a saved thread, in the module of a submission that
    /// resumes ([`Bindings::resumes`](super::Bindings)).
    pub(super) way: Option<Way>,
}

/// The variables of a thread that goes on where it saved itself.
#[derive(Clone, Copy)]
pub(super) struct Way {
    /// The thread is on its way to the loop it saved itself in: it runs
    /// nothing until that loop's pass starts.
    pub(super) resuming: Id,
    /// That loop, by its order in the main part.
    pub(super) target: Id,
}

/// What a special register of GF23 is in a kernel.
enum Sr {
    Grid(u32),
    Group(u32),
    Local(u32),
    Index,
    Size(u32),
}

fn kernel_sr(code: u32) -> Result<Sr, String> {
    Ok(match code {
        80..=82 => Sr::Grid(code - 80),
        0..=2 => Sr::Group(code),
        48..=50 => Sr::Local(code - 48),
        51 => Sr::Index,
        4..=6 => Sr::Size(code - 4),
        // G2550 (card #3640): the size that the dispatch names.
        8..=10 => Sr::Size(code - 8),
        other => {
            return Err(format!(
                "special register {} has no meaning in a kernel of the host",
                crate::isa::enum_name(crate::isa::SR, other).unwrap_or("?")
            ));
        }
    })
}

/// The deepest thread group that every Vulkan device runs
/// (`maxComputeWorkGroupSize`): the promised sizes are 128, 128 and 64.
const MOST_DEPTH: u32 = 64;

/// The shape in which the host runs a thread group of `local` (stop G3121, card
/// #3731): a deeper one than [`MOST_DEPTH`] as one row of its threads, in the
/// order of their index. The M1 runs 1024 on each axis, and a compute job of
/// 27.3.1 has groups of 1x1x320, which an NVIDIA card does not take. The module
/// gives the kernel its places in the guest's shape. The groups of a launch are
/// the same in number and place.
pub fn host_group(local: [u32; 3]) -> [u32; 3] {
    match local {
        [x, y, z] if z > MOST_DEPTH => [x.saturating_mul(y).saturating_mul(z), 1, 1],
        _ => local,
    }
}

impl Tx<'_> {
    /// Whether the host runs the group of the kernel as one row ([`host_group`]).
    pub(super) fn in_one_row(&self) -> bool {
        host_group(self.bindings.local_size) != self.bindings.local_size
    }

    /// Axis `c` of the thread's place in its group.
    fn local_invocation(&mut self, c: u32) -> Id {
        if !self.in_one_row() {
            let var = self.uvec3_input(1, BUILTIN_LOCAL_INVOCATION_ID);
            return self.uvec3_component(var, c);
        }
        let u = u32_type();
        let [x, y, _] = self.bindings.local_size;
        let index = self.host_index();
        let (below, size) = [(1, Some(x)), (x, Some(y)), (x * y, None)][c as usize];
        let below = self.m.constant_u32(below);
        let place = self.m.emit(op::U_DIV, &u, &[index, below]);
        match size {
            Some(size) => {
                let size = self.m.constant_u32(size);
                self.m.emit(op::U_MOD, &u, &[place, size])
            }
            None => place,
        }
    }

    /// Axis `c` of the thread's place in the host's dispatch, of a group that the
    /// host runs as one row.
    pub(super) fn row_invocation(&mut self, c: u32) -> Id {
        let u = u32_type();
        let var = self.uvec3_input(0, BUILTIN_WORKGROUP_ID);
        let group = self.uvec3_component(var, c);
        let local = self.m.constant_u32(self.bindings.local_size[c as usize]);
        let first = self.m.emit(op::I_MUL, &u, &[group, local]);
        let place = self.local_invocation(c);
        self.m.emit(op::I_ADD, &u, &[first, place])
    }

    /// A `uvec3` input built-in, made once.
    fn uvec3_input(&mut self, which: u8, builtin: u32) -> Id {
        let slot = match which {
            0 => &mut self.ks.workgroup,
            _ => &mut self.ks.local_id,
        };
        if let Some(v) = *slot {
            return v;
        }
        let v3 = Type::Vector(Box::new(u32_type()), 3);
        let v = self.input(&v3, builtin);
        match which {
            0 => self.ks.workgroup = Some(v),
            _ => self.ks.local_id = Some(v),
        }
        v
    }

    fn uvec3_component(&mut self, var: Id, c: u32) -> Id {
        let v3 = Type::Vector(Box::new(u32_type()), 3);
        let v = self.m.emit(op::LOAD, &v3, &[var]);
        self.m.emit(op::COMPOSITE_EXTRACT, &u32_type(), &[v, c])
    }

    /// The value of the special register `code` in a kernel.
    pub(super) fn kernel_sr(&mut self, code: u32) -> Result<Id, String> {
        Ok(match kernel_sr(code)? {
            Sr::Grid(c) => self.pixel(c),
            Sr::Group(c) => {
                let var = self.uvec3_input(0, BUILTIN_WORKGROUP_ID);
                let group = self.uvec3_component(var, c);
                let base = self.group_base(c);
                self.m.emit(op::I_ADD, &u32_type(), &[group, base])
            }
            Sr::Local(c) => self.local_invocation(c),
            Sr::Index if self.bindings.tile_threads => self.tile_thread_index()?,
            Sr::Index => self.host_index(),
            Sr::Size(c) => self.m.constant_u32(self.bindings.local_size[c as usize]),
        })
    }

    /// The number of the invocation in its group, as the host counts.
    pub(super) fn host_index(&mut self) -> Id {
        let var = match self.ks.index {
            Some(v) => v,
            None => {
                let v = self.input(&u32_type(), BUILTIN_LOCAL_INVOCATION_INDEX);
                self.ks.index = Some(v);
                v
            }
        };
        self.m.emit(op::LOAD, &u32_type(), &[var])
    }

    /// The index of a thread in a group that is a tile of a pass
    /// ([`Bindings::tile_threads`](super::Bindings::tile_threads)), from its
    /// place `x`, `y` in the tile.
    fn tile_thread_index(&mut self) -> Result<Id, String> {
        let [w, h, d] = self.bindings.local_size;
        if w % 16 != 0 || h % 4 != 0 || d != 1 {
            return Err(format!(
                "the thread index in a tile of {w} by {h} by {d}, not of whole strips (G2561)"
            ));
        }
        let u = u32_type();
        let [x, y] = [0, 1].map(|c| {
            let var = self.uvec3_input(1, BUILTIN_LOCAL_INVOCATION_ID);
            self.uvec3_component(var, c)
        });
        // Bits of x or y, moved up to their place in the index.
        let mut index = self.m.constant_u32(0);
        for (v, mask, up) in [
            (x, 1u32, 0u32),
            (y, 1, 1),
            (x, 6, 1),
            (y, 2, 3),
            (x, 8, 2),
            (y, !3, 4),
        ] {
            let mask = self.m.constant_u32(mask);
            let up = self.m.constant_u32(up);
            let bits = self.m.emit(op::BITWISE_AND, &u, &[v, mask]);
            let bits = self.m.emit(op::SHIFT_LEFT_LOGICAL, &u, &[bits, up]);
            index = self.m.emit(op::BITWISE_OR, &u, &[index, bits]);
        }
        let four = self.m.constant_u32(4);
        let strip = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &u, &[x, four]);
        let threads = self.m.constant_u32(16 * h);
        let first = self.m.emit(op::I_MUL, &u, &[strip, threads]);
        Ok(self.m.emit(op::I_ADD, &u, &[first, index]))
    }

    /// GZ28y: axis `c` of the first thread group of the part of the
    /// launch ([`PUSH_GROUP_BASE`]).
    fn group_base(&mut self, c: u32) -> Id {
        let base = self.push_word(PUSH_GROUP_BASE + 8 * c);
        self.m.emit(op::U_CONVERT, &u32_type(), &[base])
    }

    /// GZ28y: the place in the launch on axis `c` of the thread whose
    /// place in the host's dispatch is `id`: `id` and the part's first
    /// group times the local size.
    pub(super) fn in_launch(&mut self, c: u32, id: Id) -> Id {
        let base = self.group_base(c);
        let local = self.m.constant_u32(self.bindings.local_size[c as usize]);
        let first = self.m.emit(op::I_MUL, &u32_type(), &[base, local]);
        self.m.emit(op::I_ADD, &u32_type(), &[first, id])
    }

    /// The guard of the global size, at the start of a kernel: an
    /// invocation past the global size on any axis returns, or, in a kernel
    /// with a barrier, has its flag cleared (GZ15).
    pub(super) fn kernel_guard(&mut self, barrier: bool) {
        let w = u64_type();
        let b = Type::Bool;
        let mut inside = None;
        for c in 0..3 {
            // GZ28y: in 64 bits, as the last group of a launch of nearly
            // 2^32 threads on an axis has places past 32 bits.
            let id = self.host_invocation(c);
            let id = self.m.emit(op::U_CONVERT, &w, &[id]);
            let base = self.push_word(PUSH_GROUP_BASE + 8 * c);
            let local = self
                .m
                .constant_u64(u64::from(self.bindings.local_size[c as usize]));
            let first = self.m.emit(op::I_MUL, &w, &[base, local]);
            let id = self.m.emit(op::I_ADD, &w, &[first, id]);
            let size = self.push_word(PUSH_GLOBAL + 8 * c);
            let lt = self.m.emit(op::U_LESS_THAN, &b, &[id, size]);
            inside = Some(match inside {
                None => lt,
                Some(prev) => self.m.emit(op::LOGICAL_AND, &b, &[prev, lt]),
            });
        }
        let inside = inside.expect("three axes");
        if barrier {
            let var = self.m.variable(crate::spirv::num::SC_PRIVATE, &b);
            self.m.emit_void(op::STORE, &[var, inside]);
            self.ks.active = Some(var);
            return;
        }
        let out = self.m.id();
        let merge = self.m.id();
        self.m.emit_void(op::SELECTION_MERGE, &[merge, 0]);
        self.m
            .emit_void(op::BRANCH_CONDITIONAL, &[inside, merge, out]);
        self.m.label(out);
        self.m.emit_void(op::RETURN, &[]);
        self.m.label(merge);
    }

    /// The end of a pass through a loop of `weight` steps (#1882; #1889 in
    /// a vertex or fragment shader of a draw, whose budget and status are at
    /// [`PUSH_DRAW_BUDGET`] and [`PUSH_DRAW_STATUS`]): the thread adds them
    /// to its count, and a thread whose count passes the
    /// budget of the submission ([`PUSH_BUDGET`]) leaves every loop and
    /// writes nothing more, as an inactive thread, and sets the status word
    /// ([`PUSH_STATUS`]), by which the host refuses the job. So no thread
    /// of a submission runs more than its budget of steps, whatever its
    /// loops count, and the host's time of the submission is bounded.
    /// #1912: in the `saves_at`th loop of the main part of a kernel that
    /// can save its threads, such a thread saves itself instead
    /// (`resume.rs`).
    pub(super) fn count_steps(&mut self, weight: u64, saves_at: Option<u32>) {
        let w = u64_type();
        let b = Type::Bool;
        let var = match self.ks.steps {
            Some(v) => v,
            None => {
                let c0 = self.m.constant_u64(0);
                let v = self.m.variable_init(crate::spirv::num::SC_PRIVATE, &w, c0);
                self.ks.steps = Some(v);
                v
            }
        };
        let before = self.m.emit(op::LOAD, &w, &[var]);
        let k = self.m.constant_u64(weight);
        let taken = self.m.emit(op::I_ADD, &w, &[before, k]);
        self.m.emit_void(op::STORE, &[var, taken]);
        let kernel = self.stage == Stage::Kernel;
        let (budget_at, status_at) = if kernel {
            (PUSH_BUDGET, PUSH_STATUS)
        } else {
            (PUSH_DRAW_BUDGET, PUSH_DRAW_STATUS)
        };
        let budget = self.push_word(budget_at);
        let over = self.m.emit(op::U_GREATER_THAN, &b, &[taken, budget]);
        let over = if kernel {
            over
        } else {
            let render = self.render_over(before, taken, status_at);
            self.m.emit(op::LOGICAL_OR, &b, &[over, render])
        };
        let then = self.m.id();
        let merge = self.m.id();
        self.m.emit_void(op::SELECTION_MERGE, &[merge, 0]);
        self.m
            .emit_void(op::BRANCH_CONDITIONAL, &[over, then, merge]);
        self.m.label(then);
        match saves_at.filter(|_| kernel && self.ks.resume.is_some()) {
            // #1912: an active thread with a save area saves itself and
            // stops; one with none is refused as before; an inactive one
            // leaves the loop, and the loop around it saves it.
            Some(loop_index) => {
                let exec = self.exec.expect("a loop has the flag");
                let active = self.m.emit(op::LOAD, &b, &[exec]);
                let save = self.push_word(PUSH_SAVE);
                let c0 = self.m.constant_u64(0);
                let has = self.m.emit(op::I_NOT_EQUAL, &b, &[save, c0]);
                let can = self.m.emit(op::LOGICAL_AND, &b, &[active, has]);
                let saving = self.m.id();
                let saved = self.m.id();
                self.m.emit_void(op::SELECTION_MERGE, &[saved, 0]);
                self.m
                    .emit_void(op::BRANCH_CONDITIONAL, &[can, saving, saved]);
                self.m.label(saving);
                self.save_thread(loop_index);
                self.stop_thread();
                self.m.emit_void(op::BRANCH, &[saved]);
                self.m.label(saved);
                let none = self.m.emit(op::LOGICAL_NOT, &b, &[has]);
                let refusing = self.m.id();
                let refused = self.m.id();
                self.m.emit_void(op::SELECTION_MERGE, &[refused, 0]);
                self.m
                    .emit_void(op::BRANCH_CONDITIONAL, &[none, refusing, refused]);
                self.m.label(refusing);
                self.overrun(status_at);
                self.m.emit_void(op::BRANCH, &[refused]);
                self.m.label(refused);
            }
            None => self.overrun(status_at),
        }
        self.m.emit_void(op::BRANCH, &[merge]);
        self.m.label(merge);
    }

    /// A thread that stops in its loops: so many pops from active that it
    /// leaves every loop and writes nothing more (#1882).
    fn stop_thread(&mut self) {
        let r0l = self.m.constant_u16(OVERRUN_R0L);
        self.store_half(true, 0, r0l);
        let exec = self.exec.expect("a loop has the flag");
        let off = self.m.constant_bool(false);
        self.m.emit_void(op::STORE, &[exec, off]);
    }

    /// A thread past its budget that is refused: it stops and sets the
    /// status word at `status_at`, when it has an address.
    fn overrun(&mut self, status_at: u32) {
        self.stop_thread();
        self.set_status(status_at, OVERRUN);
    }

    /// Card #3483: a kernel's thread that calls a function which the program
    /// was not made with: it stops, and where `refused` it sets the status word
    /// to [`UNCALLED`]. An invocation past the global size is no thread, and
    /// sets nothing.
    /// G2210: a thread of a draw puts the function `to` into the status
    /// buffer, where the shader checks it.
    pub(super) fn uncalled(&mut self, refused: bool, to: Id) {
        self.stop_thread();
        if self.stage == Stage::Fragment {
            if self.call_check {
                self.set_call_status(to);
            }
        } else if refused {
            self.in_grid(|tx| tx.set_status(PUSH_STATUS, UNCALLED));
        }
    }

    /// The code of `then` for the threads of the grid alone: a kernel with a
    /// barrier also runs the invocations of a group that are past the global
    /// size ([`Tx::kernel_guard`]).
    pub(super) fn in_grid(&mut self, then: impl FnOnce(&mut Self)) {
        let Some(var) = self.ks.active else {
            return then(self);
        };
        let inside = self.m.emit(op::LOAD, &Type::Bool, &[var]);
        let block = self.m.id();
        let merge = self.m.id();
        self.m.emit_void(op::SELECTION_MERGE, &[merge, 0]);
        self.m
            .emit_void(op::BRANCH_CONDITIONAL, &[inside, block, merge]);
        self.m.label(block);
        then(self);
        self.m.emit_void(op::BRANCH, &[merge]);
        self.m.label(merge);
    }

    /// Set the status word at `status_at` to `value`, when it has an address.
    fn set_status(&mut self, status_at: u32, value: u32) {
        let b = Type::Bool;
        let status = self.push_word(status_at);
        let c0 = self.m.constant_u64(0);
        let named = self.m.emit(op::I_NOT_EQUAL, &b, &[status, c0]);
        let write = self.m.id();
        let written = self.m.id();
        self.m.emit_void(op::SELECTION_MERGE, &[written, 0]);
        self.m
            .emit_void(op::BRANCH_CONDITIONAL, &[named, write, written]);
        self.m.label(write);
        let ty = Type::Pointer(SC_PHYSICAL_STORAGE_BUFFER, Box::new(u32_type()));
        let ptr = self.m.emit(OP_CONVERT_U_TO_PTR, &ty, &[status]);
        let value = self.m.constant_u32(value);
        self.m
            .emit_void(op::STORE, &[ptr, value, MEMORY_ACCESS_VOLATILE_ALIGNED, 4]);
        self.m.emit_void(op::BRANCH, &[written]);
        self.m.label(written);
    }

    /// G2031: a thread whose texture number `number` names no texture it can
    /// sample puts the number plus 1 into [`DRAW_STATUS_TEXTURE`], or into
    /// [`STATUS_TEXTURE`] of a kernel (G2559), when the status word has an
    /// address.
    pub(super) fn set_texture_status(&mut self, number: Id) {
        if self.stage == Stage::Kernel {
            let status = self.push_word(PUSH_STATUS);
            let c0 = self.m.constant_u64(0);
            let named = self.m.emit(op::I_NOT_EQUAL, &Type::Bool, &[status, c0]);
            let merge = self.when(named);
            let off = self.m.constant_u64(STATUS_TEXTURE);
            let at = self.m.emit(op::I_ADD, &u64_type(), &[status, off]);
            let one = self.m.constant_u32(1);
            let value = self.m.emit(op::I_ADD, &u32_type(), &[number, one]);
            self.store_word(at, value);
            self.close(merge);
            return;
        }
        self.set_draw_status(DRAW_STATUS_TEXTURE, op::I_ADD, number);
    }

    /// G2210: a thread of a draw that calls the function at `to`, which the
    /// program was not made with, puts it into [`DRAW_STATUS_CALL`].
    pub(super) fn set_call_status(&mut self, to: Id) {
        self.set_draw_status(DRAW_STATUS_CALL, op::BITWISE_OR, to);
    }

    /// Put `value`, with 1 added to it by `with`, at the byte `offset` of the
    /// status buffer of a draw, when the status word has an address.
    fn set_draw_status(&mut self, offset: u64, with: u16, value: Id) {
        let (w, u, b) = (u64_type(), u32_type(), Type::Bool);
        let status = self.push_word(PUSH_DRAW_STATUS);
        let c0 = self.m.constant_u64(0);
        let named = self.m.emit(op::I_NOT_EQUAL, &b, &[status, c0]);
        let write = self.m.id();
        let written = self.m.id();
        self.m.emit_void(op::SELECTION_MERGE, &[written, 0]);
        self.m
            .emit_void(op::BRANCH_CONDITIONAL, &[named, write, written]);
        self.m.label(write);
        let at = self.m.constant_u64(offset);
        let at = self.m.emit(op::I_ADD, &w, &[status, at]);
        let ty = Type::Pointer(SC_PHYSICAL_STORAGE_BUFFER, Box::new(u.clone()));
        let ptr = self.m.emit(OP_CONVERT_U_TO_PTR, &ty, &[at]);
        let one = self.m.constant_u32(1);
        let value = self.m.emit(with, &u, &[value, one]);
        self.m
            .emit_void(op::STORE, &[ptr, value, MEMORY_ACCESS_VOLATILE_ALIGNED, 4]);
        self.m.emit_void(op::BRANCH, &[written]);
        self.m.label(written);
    }

    /// G2054: a thread whose block write names `level`, a 32-bit value, of
    /// an image of `count` levels: past them, it sets the word at
    /// [`STATUS_LEVEL`], when the status word has an address.
    pub(super) fn check_level(&mut self, level: Id, count: u32) {
        let b = Type::Bool;
        let count = self.m.constant_u32(count);
        let other = self.m.emit(op::U_GREATER_THAN_EQUAL, &b, &[level, count]);
        self.set_level_status(other, 1);
    }

    /// Where `other` holds, put `value` into the word at [`STATUS_LEVEL`], when
    /// the status word has an address.
    pub(super) fn set_level_status(&mut self, other: Id, value: u32) {
        let b = Type::Bool;
        let status = self.push_word(PUSH_STATUS);
        let c0 = self.m.constant_u64(0);
        let named = self.m.emit(op::I_NOT_EQUAL, &b, &[status, c0]);
        let set = self.m.emit(op::LOGICAL_AND, &b, &[other, named]);
        let merge = self.when(set);
        let off = self.m.constant_u64(STATUS_LEVEL);
        let at = self.m.emit(op::I_ADD, &u64_type(), &[status, off]);
        let value = self.m.constant_u32(value);
        self.store_word(at, value);
        self.close(merge);
    }

    /// #1908: whether the render is past its steps, after a pass of a
    /// draw's thread took its count from `before` to `taken`: where the
    /// pass reached the chunk of the thread's next report
    /// ([`RENDER_REPORT_CHUNKS`]) and the status word has an address, the
    /// thread adds the chunks since its last report to the render's count
    /// ([`DRAW_STATUS_COUNT`]) and compares the sum with the host's limit
    /// ([`DRAW_STATUS_LIMIT`]); else it is not past. An add that wraps the
    /// count carries into [`DRAW_STATUS_CARRY`], and a thread that wraps it
    /// or finds the carry set is past (#1916).
    fn render_over(&mut self, before: Id, taken: Id, status_at: u32) -> Id {
        let w = u64_type();
        let u = u32_type();
        let b = Type::Bool;
        let chunk = |tx: &mut Self, steps: Id| {
            let shift = tx.m.constant_u64(u64::from(RENDER_CHUNK_SHIFT));
            let chunks = tx.m.emit(op::SHIFT_RIGHT_LOGICAL, &w, &[steps, shift]);
            tx.m.emit(op::U_CONVERT, &u, &[chunks])
        };
        let from = chunk(self, before);
        let to = chunk(self, taken);
        // The highest bit that differs is above those of `from`: `to` reached
        // the next power of two.
        let differ = self.m.emit(op::BITWISE_XOR, &u, &[from, to]);
        let doubled = self.m.emit(op::U_GREATER_THAN, &b, &[differ, from]);
        let far = self.m.constant_u32(RENDER_REPORT_CHUNKS);
        let far = self.m.emit(op::U_GREATER_THAN_EQUAL, &b, &[differ, far]);
        let reached = self.m.emit(op::LOGICAL_OR, &b, &[doubled, far]);
        let status = self.push_word(status_at);
        let c0 = self.m.constant_u64(0);
        let named = self.m.emit(op::I_NOT_EQUAL, &b, &[status, c0]);
        let go = self.m.emit(op::LOGICAL_AND, &b, &[reached, named]);
        let no = self.m.constant_bool(false);
        let flag = self.m.variable(crate::spirv::num::SC_PRIVATE, &b);
        self.m.emit_void(op::STORE, &[flag, no]);
        let zero = self.m.constant_u32(0);
        let reported = match self.ks.reported {
            Some(var) => var,
            None => {
                let var = self
                    .m
                    .variable_init(crate::spirv::num::SC_PRIVATE, &u, zero);
                self.ks.reported = Some(var);
                var
            }
        };
        let reports = self.when(go);
        let last = self.m.emit(op::LOAD, &u, &[reported]);
        self.m.emit_void(op::STORE, &[reported, to]);
        let chunks = self.m.emit(op::I_SUB, &u, &[to, last]);
        let ty = Type::Pointer(SC_PHYSICAL_STORAGE_BUFFER, Box::new(u.clone()));
        let word = |tx: &mut Self, at: u64| {
            let at = tx.m.constant_u64(at);
            let at = tx.m.emit(op::I_ADD, &w, &[status, at]);
            tx.m.emit(OP_CONVERT_U_TO_PTR, &ty, &[at])
        };
        let count = word(self, DRAW_STATUS_COUNT);
        let scope = self.m.constant_u32(SCOPE_DEVICE);
        let had = self
            .m
            .emit(OP_ATOMIC_I_ADD, &u, &[count, scope, zero, chunks]);
        let sum = self.m.emit(op::I_ADD, &u, &[had, chunks]);
        // #1916: an add that wraps the low half carries into the high one.
        let wrapped = self.m.emit(op::U_LESS_THAN, &b, &[sum, had]);
        let carries = self.when(wrapped);
        let carry = word(self, DRAW_STATUS_CARRY);
        let one = self.m.constant_u32(1);
        self.m.emit(OP_ATOMIC_I_ADD, &u, &[carry, scope, zero, one]);
        self.close(carries);
        // The limit, the carry and the most chunks of a thread are one after
        // the other.
        // F3 of #1916's review (#1928): the read of the carry is volatile
        // and not an acquire. A carry publishes no other write: a thread
        // that finds it set only stops, and reads nothing after it that
        // the thread which carried wrote. Acquire orders later reads after
        // this one, which no later read here needs. Volatile, under the
        // GLSL450 memory model, reads the word from memory at each report,
        // so a carry that one read misses is seen at the thread's next
        // one. The thread whose add wrapped stops on `wrapped`, without
        // this read, and the host reads both words after the fence.
        let t = Type::Vector(Box::new(u.clone()), 3);
        let ptr_ty = Type::Pointer(SC_PHYSICAL_STORAGE_BUFFER, Box::new(t.clone()));
        let at = self.m.constant_u64(DRAW_STATUS_LIMIT);
        let at = self.m.emit(op::I_ADD, &w, &[status, at]);
        let at = self.m.emit(OP_CONVERT_U_TO_PTR, &ptr_ty, &[at]);
        let words = self
            .m
            .emit(op::LOAD, &t, &[at, MEMORY_ACCESS_VOLATILE_ALIGNED, 4]);
        let [limit, high, most] =
            [0, 1, 2].map(|n| self.m.emit(op::COMPOSITE_EXTRACT, &u, &[words, n]));
        // GD30 of GZ32l: the most chunks one thread has reached, which
        // sizes the next part of a render in parts.
        let more = self.m.emit(op::U_GREATER_THAN, &b, &[to, most]);
        let raises = self.when(more);
        let most = word(self, DRAW_STATUS_MOST);
        self.m.emit(OP_ATOMIC_U_MAX, &u, &[most, scope, zero, to]);
        self.close(raises);
        let high = self.m.emit(op::I_NOT_EQUAL, &b, &[high, zero]);
        let past = self.m.emit(op::U_GREATER_THAN, &b, &[sum, limit]);
        let past = self.m.emit(op::LOGICAL_OR, &b, &[past, wrapped]);
        let past = self.m.emit(op::LOGICAL_OR, &b, &[past, high]);
        self.m.emit_void(op::STORE, &[flag, past]);
        self.close(reports);
        self.m.emit(op::LOAD, &b, &[flag])
    }

    /// N3 of GZ33o (#2254): at the end of a vertex shader of a draw that
    /// writes `PointSize`, where the status word has an address
    /// ([`PUSH_DRAW_STATUS`]): a size past the host's largest point
    /// ([`DRAW_STATUS_POINT_LIMIT`]) raises [`DRAW_STATUS_POINT`] to its
    /// bits, by which the host refuses the draw.
    pub(super) fn point_size_check(&mut self, size_var: Id) {
        let w = u64_type();
        let u = u32_type();
        let f = Type::Float;
        let b = Type::Bool;
        let status = self.push_word(PUSH_DRAW_STATUS);
        let c0 = self.m.constant_u64(0);
        let named = self.m.emit(op::I_NOT_EQUAL, &b, &[status, c0]);
        let then = self.m.id();
        let merge = self.m.id();
        self.m.emit_void(op::SELECTION_MERGE, &[merge, 0]);
        self.m
            .emit_void(op::BRANCH_CONDITIONAL, &[named, then, merge]);
        self.m.label(then);
        let ty = Type::Pointer(SC_PHYSICAL_STORAGE_BUFFER, Box::new(u.clone()));
        let size = self.m.emit(op::LOAD, &f, &[size_var]);
        let at = self.m.constant_u64(DRAW_STATUS_POINT_LIMIT);
        let at = self.m.emit(op::I_ADD, &w, &[status, at]);
        let limit = self.m.emit(OP_CONVERT_U_TO_PTR, &ty, &[at]);
        let limit = self
            .m
            .emit(op::LOAD, &u, &[limit, MEMORY_ACCESS_ALIGNED, 4]);
        let limit = self.m.emit(op::BITCAST, &f, &[limit]);
        let over = self.m.emit(op::F_ORD_GREATER_THAN, &b, &[size, limit]);
        let raise = self.m.id();
        let raised = self.m.id();
        self.m.emit_void(op::SELECTION_MERGE, &[raised, 0]);
        self.m
            .emit_void(op::BRANCH_CONDITIONAL, &[over, raise, raised]);
        self.m.label(raise);
        let bits = self.m.emit(op::BITCAST, &u, &[size]);
        let at = self.m.constant_u64(DRAW_STATUS_POINT);
        let at = self.m.emit(op::I_ADD, &w, &[status, at]);
        let word = self.m.emit(OP_CONVERT_U_TO_PTR, &ty, &[at]);
        let scope = self.m.constant_u32(SCOPE_DEVICE);
        let relaxed = self.m.constant_u32(0);
        self.m
            .emit(OP_ATOMIC_U_MAX, &u, &[word, scope, relaxed, bits]);
        self.m.emit_void(op::BRANCH, &[raised]);
        self.m.label(raised);
        self.m.emit_void(op::BRANCH, &[merge]);
        self.m.label(merge);
    }

    pub(super) fn store(&mut self, ins: &Instr) -> Result<(), String> {
        // GZ18b: a vertex shader stores too, the transform feedback that
        // Mesa's rasterization shader of a geometry shader writes. A store
        // there is the same write through the address table of the draw's
        // push constants; the vertex stage may run a vertex more than once,
        // and those stores write the same value at the same address.
        // GZ26b2d: a fragment shader of a draw stores too, as GLSL's
        // stores to a storage buffer. A helper invocation's store has no
        // effect in Vulkan, as on the GPU.
        match self.stage {
            Stage::Kernel => {}
            Stage::Vertex | Stage::Fragment => self.writes_memory(),
            Stage::Compute => {
                return Err("store outside a kernel, a vertex or a fragment shader".into());
            }
        }
        let (value, base, index) = (ins.srcs[0], ins.srcs[1], ins.srcs[2]);
        let format = enum_name(crate::isa::FORMAT, ins.modifier("format").unwrap_or(0));
        // GZ28r, GZ31c: a packed format converts the components, floats
        // of 32 or 16 bits as the registers are, into one 32-bit element:
        // the first three of a packed float format, all four of rgb10a2.
        let packed = format.and_then(super::TexelFormat::isa_packed);
        let size: u64 = match format {
            Some("i8") => 1,
            Some("i16") => 2,
            Some("i32") => 4,
            _ if packed.is_some() => 4,
            other => {
                return Err(format!(
                    "the format {} converts, which only i8, i16 and i32 do not",
                    other.unwrap_or("?")
                ));
            }
        };
        if value.kind != Kind::Reg || (value.size != 32 && size == 4 && packed.is_none()) {
            return Err("a 32-bit element from 16-bit registers".into());
        }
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
        let shift = u64::from(ins.modifier("shift").unwrap_or(0));
        let scale = self.m.constant_u64(size << shift);
        let offset = self.m.emit(op::I_MUL, &w, &[index, scale]);
        let element = self.m.emit(op::I_ADD, &w, &[base, offset]);
        let mask = ins.modifier("mask").unwrap_or(0);
        if let Some(f) = packed {
            return self.store_packed(&f, &value, element, mask);
        }
        let mut parts = Vec::new();
        for c in 0..4u64 {
            if mask & (1 << c) == 0 {
                continue;
            }
            let n = parts.len() as u16;
            parts.push((c, self.read(&value, n, false).ok_or("value")?));
        }
        if parts.len() != usize::from(value.count) {
            return Err("the mask and the registers differ".into());
        }
        // The components one after another, whole words of them.
        let first = parts.first().map_or(0, |p| p.0);
        let runs = parts.iter().zip(first..).all(|(p, c)| p.0 == c);
        let bytes = parts.len() as u64 * size;
        let each = if runs && bytes >= 4 && bytes.is_multiple_of(4) && parts.len() > 1 {
            let k = self.m.constant_u64(first * size);
            let start = self.m.emit(op::I_ADD, &w, &[element, k]);
            let values: Vec<Id> = parts.iter().map(|p| p.1).collect();
            Some(self.store_span(start, &values, size))
        } else {
            None
        };
        for (c, v) in parts {
            let k = self.m.constant_u64(c * size);
            let va = self.m.emit(op::I_ADD, &w, &[element, k]);
            self.device_store(va, v, size);
        }
        if let Some(merge) = each {
            self.m.emit_void(op::BRANCH, &[merge]);
            self.m.label(merge);
        }
        Ok(())
    }

    /// GZ28r, GZ31c: the store of the components of `mask` in `value` as
    /// one element of the packed format `f` at the GPU address `element`.
    /// A component the mask leaves out is zero.
    fn store_packed(
        &mut self,
        f: &super::TexelFormat,
        value: &Operand,
        element: Id,
        mask: u32,
    ) -> Result<(), String> {
        let zero = self.m.constant_u32(0);
        let mut comps = [zero; 4];
        let mut n: u16 = 0;
        for (c, comp) in comps.iter_mut().enumerate() {
            if mask & (1 << c) == 0 {
                continue;
            }
            let v = self.read(value, n, false).ok_or("value")?;
            *comp = if value.size == 16 {
                let h = self.unhalf(v);
                self.m.emit(op::BITCAST, &u32_type(), &[h])
            } else {
                v
            };
            n += 1;
        }
        if n != u16::from(value.count) {
            return Err("the mask and the registers differ".into());
        }
        let word = self.encode_texel(f, comps)[0];
        self.device_store(element, word, 4);
        Ok(())
    }

    /// Write `values`, elements of `size` bytes that fill whole words, from
    /// the GPU address `start` with one walk of the address table and one
    /// store, where the address is a multiple of four and the words are all
    /// in one page (card #3221). The block left open is the one for
    /// every other address, which writes element by element and then branches
    /// to the label given back.
    fn store_span(&mut self, start: Id, values: &[Id], size: u64) -> Id {
        let w = u64_type();
        let u = u32_type();
        let b = Type::Bool;
        let count = values.len() as u64 * size / 4;
        let c0 = self.m.constant_u64(0);
        let three = self.m.constant_u64(3);
        let k14 = self.m.constant_u64(14);
        let k = self.m.constant_u64(4 * (count - 1));
        let low = self.m.emit(op::BITWISE_AND, &w, &[start, three]);
        let aligned = self.m.emit(op::I_EQUAL, &b, &[low, c0]);
        let last = self.m.emit(op::I_ADD, &w, &[start, k]);
        let differ = self.m.emit(op::BITWISE_XOR, &w, &[start, last]);
        let pages = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &w, &[differ, k14]);
        let same = self.m.emit(op::I_EQUAL, &b, &[pages, c0]);
        let whole = self.m.emit(op::LOGICAL_AND, &b, &[aligned, same]);
        let one = self.m.id();
        let each = self.m.id();
        let merge = self.m.id();
        self.m.emit_void(op::SELECTION_MERGE, &[merge, 0]);
        self.m
            .emit_void(op::BRANCH_CONDITIONAL, &[whole, one, each]);
        self.m.label(one);
        let (at, present) = self.device_address(start);
        let write = self.may_write(present);
        let then = self.m.id();
        let done = self.m.id();
        self.m.emit_void(op::SELECTION_MERGE, &[done, 0]);
        self.m
            .emit_void(op::BRANCH_CONDITIONAL, &[write, then, done]);
        self.m.label(then);
        // All its words are in the page of the first.
        self.mark_written(start);
        let mask = self.m.constant_u32(((1u64 << (8 * size)) - 1) as u32);
        let words: Vec<Id> = values
            .chunks((4 / size) as usize)
            .map(|elements| {
                let mut word = elements[0];
                if size < 4 {
                    word = self.m.emit(op::BITWISE_AND, &u, &[word, mask]);
                }
                for (n, v) in elements.iter().enumerate().skip(1) {
                    let shift = self.m.constant_u32(8 * size as u32 * n as u32);
                    let v = self.m.emit(op::BITWISE_AND, &u, &[*v, mask]);
                    let v = self.m.emit(op::SHIFT_LEFT_LOGICAL, &u, &[v, shift]);
                    word = self.m.emit(op::BITWISE_OR, &u, &[word, v]);
                }
                word
            })
            .collect();
        let (t, value) = match words[..] {
            [word] => (u, word),
            _ => {
                let t = Type::Vector(Box::new(u), words.len() as u32);
                let value = self.m.emit(op::COMPOSITE_CONSTRUCT, &t, &words);
                (t, value)
            }
        };
        let ptr_ty = Type::Pointer(SC_PHYSICAL_STORAGE_BUFFER, Box::new(t));
        let ptr = self.m.emit(OP_CONVERT_U_TO_PTR, &ptr_ty, &[at]);
        self.m
            .emit_void(op::STORE, &[ptr, value, MEMORY_ACCESS_VOLATILE_ALIGNED, 4]);
        self.m.emit_void(op::BRANCH, &[done]);
        self.m.label(done);
        self.m.emit_void(op::BRANCH, &[merge]);
        self.m.label(each);
        merge
    }

    /// `write`, for an invocation whose writes count: one inside the global
    /// size, and of a fragment program one whose sample passed its tests.
    fn may_write(&mut self, write: Id) -> Id {
        let b = Type::Bool;
        let write = match self.ks.active {
            Some(var) => {
                let a = self.m.emit(op::LOAD, &b, &[var]);
                self.m.emit(op::LOGICAL_AND, &b, &[write, a])
            }
            None => write,
        };
        // GZ33r (C8 of GZ33c): a fragment program whose tests kill its
        // samples (`frag::plain_writes_tested`) writes only for a sample
        // that passed them so far.
        match self.plain_write_passed() {
            Some(passed) => self.m.emit(op::LOGICAL_AND, &b, &[write, passed]),
            None => write,
        }
    }

    /// Write the low `size` bytes of `value` at the GPU address `va`
    /// through the address table, when it maps and is a multiple of
    /// `size`: a 32-bit store, or for one or two bytes an atomic AND and OR
    /// on the word that holds them.
    pub(super) fn device_store(&mut self, va: Id, value: Id, size: u64) {
        let w = u64_type();
        let u = u32_type();
        let b = Type::Bool;
        let not3 = self.m.constant_u64(!3);
        let word = self.m.emit(op::BITWISE_AND, &w, &[va, not3]);
        let (at, present) = self.device_address(word);
        let misaligned = self.m.constant_u64(size - 1);
        let c0 = self.m.constant_u64(0);
        let low = self.m.emit(op::BITWISE_AND, &w, &[va, misaligned]);
        let aligned = self.m.emit(op::I_EQUAL, &b, &[low, c0]);
        let write = self.m.emit(op::LOGICAL_AND, &b, &[present, aligned]);
        let write = self.may_write(write);
        let then = self.m.id();
        let merge = self.m.id();
        self.m.emit_void(op::SELECTION_MERGE, &[merge, 0]);
        self.m
            .emit_void(op::BRANCH_CONDITIONAL, &[write, then, merge]);
        self.m.label(then);
        self.mark_written(va);
        let ptr_ty = Type::Pointer(SC_PHYSICAL_STORAGE_BUFFER, Box::new(u.clone()));
        let ptr = self.m.emit(OP_CONVERT_U_TO_PTR, &ptr_ty, &[at]);
        if size == 4 {
            self.m
                .emit_void(op::STORE, &[ptr, value, MEMORY_ACCESS_VOLATILE_ALIGNED, 4]);
        } else {
            let three = self.m.constant_u64(3);
            let byte = self.m.emit(op::BITWISE_AND, &w, &[va, three]);
            let byte = self.m.emit(op::U_CONVERT, &u, &[byte]);
            let eight = self.m.constant_u32(8);
            let shift = self.m.emit(op::I_MUL, &u, &[byte, eight]);
            let mask = self.m.constant_u32(((1u64 << (8 * size)) - 1) as u32);
            let bits = self.m.emit(op::BITWISE_AND, &u, &[value, mask]);
            let bits = self.m.emit(op::SHIFT_LEFT_LOGICAL, &u, &[bits, shift]);
            let hole = self.m.emit(op::SHIFT_LEFT_LOGICAL, &u, &[mask, shift]);
            let keep = self.m.emit(op::NOT, &u, &[hole]);
            let scope = self.m.constant_u32(SCOPE_DEVICE);
            let relaxed = self.m.constant_u32(0);
            self.m.emit(OP_ATOMIC_AND, &u, &[ptr, scope, relaxed, keep]);
            self.m.emit(OP_ATOMIC_OR, &u, &[ptr, scope, relaxed, bits]);
        }
        self.m.emit_void(op::BRANCH, &[merge]);
        self.m.label(merge);
    }
}

#[cfg(test)]
#[path = "kernel_tests.rs"]
mod tests;
