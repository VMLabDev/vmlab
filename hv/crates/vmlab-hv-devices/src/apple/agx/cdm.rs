//! The walk of a compute job's CDM control stream (phase asahi GS2, card
//! GZ14 of `hv/docs/plans/phase-asahi/GS1-GPU.md`, GP-e, GD9, GD10): the
//! stream's blocks in order, each read with the table of `cmdbuf.rs`. Each
//! launch is one host dispatch, and the result is a value, the list of
//! launches, which the renderer runs one after the other.
//!
//! The blocks (GF21): a launch is two words (the register counts, the mode
//! and the kernel's USC word list) and then its sizes by mode; a barrier
//! ends the dispatch before it, which every dispatch does on the host
//! anyway; a stream link jumps, or calls with a return; a stream return
//! goes back to the block after the call; the terminate ends the stream.
//!
//! The three modes: `Direct` carries a global size in threads and a local
//! size. `Indirect global` carries the address of three words and a local
//! size; the three words are counts of thread groups, as in GL's indirect
//! dispatch buffer (F1 of `GZ14-REPORT.md`). `Indirect local` carries the
//! address of six words: a global size in threads and a local size. The
//! words of an indirect launch are read by [`grid`] when the launch is run,
//! after the dispatches before it have finished (GD10), not by the walk.
//!
//! Sources: GW2, Mesa at `mesa-26.3.1`: `genxml/cmdbuf.xml` (the blocks),
//! `lib/decode.c` (`agxdecode_cdm`, `agxdecode_stateful`: the length of each
//! block by mode, a link with a return pushed and a return popped),
//! `libagx/libagx_dgc.h` (`agx_cdm_launch`, `agx_cdm_barrier`,
//! `agx_grid_indirect`, `agx_grid_indirect_local`), `gallium/drivers/
//! asahi/agx_state.c` (`agx_launch`, `agx_launch_grid`: the global size
//! counted in threads, the grid table of an indirect launch is its group
//! counts), `poly/geometry.h` (the six words of `Indirect local`). Read for
//! facts under D3, nothing copied.
//!
//! What the M1 does not have or Mesa's GL driver does not write is refused
//! by name (GD8): the word of G14X's multi-cluster GPUs, a barrier with its
//! `Returns` bit, a return with no call. Every count has a limit and every
//! address is read through the caller, which reads through the job's
//! context of the UAT (GR8).

use super::cmdbuf::{Unpacked, by_name};
use super::vdm::{Read, ShaderCounts};

/// The most blocks one stream may have, links followed.
pub const MAX_BLOCKS: usize = 1 << 16;
/// The most launches of one stream.
pub const MAX_LAUNCHES: usize = 1 << 14;
/// The deepest nesting of links with a return.
pub const MAX_DEPTH: usize = 8;
/// The most threads of one thread group (GH7: what the host must offer,
/// and what Mesa's prefix sums launch).
pub const MAX_LOCAL: u32 = 1024;
/// The most thread groups on one axis of one dispatch of the host: the
/// Vulkan minimum of `maxComputeWorkGroupCount`. GZ28y: a launch may have
/// more, as the M1 runs them; it runs in parts of at most this many on
/// each axis ([`part`]), each part's first group in the kernel's push
/// constants (`translate::PUSH_GROUP_BASE`).
pub const MAX_GROUPS: u32 = 65535;
/// The most thread groups of one launch (GR8): 2^32, so that a count of
/// groups or threads of the grid fits 64 bits.
pub const MAX_LAUNCH_GROUPS: u64 = 1 << 32;

/// The block types (`CDM Block Type`).
pub mod block {
    pub const LAUNCH: u32 = 0;
    pub const STREAM_LINK: u32 = 1;
    pub const STREAM_TERMINATE: u32 = 2;
    pub const BARRIER: u32 = 3;
    pub const STREAM_RETURN: u32 = 4;
}

/// The modes of a launch (`CDM Mode`).
pub mod mode {
    pub const DIRECT: u64 = 0;
    pub const INDIRECT_GLOBAL: u64 = 1;
    pub const INDIRECT_LOCAL: u64 = 2;
}

/// The sizes of a launch, by its mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    /// A global size in threads and a local size.
    Direct { global: [u32; 3], local: [u32; 3] },
    /// The address of three words of thread group counts, and a local size.
    IndirectGlobal { va: u64, local: [u32; 3] },
    /// The address of six words: a global size in threads, a local size.
    IndirectLocal { va: u64 },
}

/// One launch of the stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Launch {
    /// Where the launch is in the stream.
    pub at: u64,
    pub counts: ShaderCounts,
    /// The kernel's USC word list, relative to the job's USC base
    /// (`usc_exec_base_cp`).
    pub pipeline: u64,
    pub size: Size,
}

/// The grid a launch runs: the sizes of its mode, read and checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grid {
    /// Threads on each axis. A thread past it does nothing (GD10).
    pub global: [u32; 3],
    /// Threads of a group on each axis.
    pub local: [u32; 3],
}

impl Grid {
    /// The thread groups on each axis: the global size divided by the
    /// local size, rounded up (GD10).
    pub fn groups(&self) -> [u32; 3] {
        [0, 1, 2].map(|d| self.global[d].div_ceil(self.local[d]))
    }

    /// The first thread group alone, or the part of it that is in the grid.
    pub fn first_group(&self) -> Grid {
        Grid {
            global: [0, 1, 2].map(|d| self.global[d].min(self.local[d])),
            local: self.local,
        }
    }

    /// The threads of one group.
    pub fn threads_per_group(&self) -> u32 {
        self.local.iter().product()
    }

    /// No thread runs: the launch is no dispatch at all.
    pub fn is_empty(&self) -> bool {
        self.global.contains(&0)
    }

    /// Whether the guard of the global size has work: some group has
    /// threads past the global size.
    pub fn is_ragged(&self) -> bool {
        (0..3).any(|d| !self.global[d].is_multiple_of(self.local[d]))
    }

    /// The thread groups of the whole grid.
    pub fn group_count(&self) -> u64 {
        self.groups().iter().map(|&g| u64::from(g)).product()
    }
}

/// The threads of the first part of a split launch (#1889): no more than
/// a GPU runs at one time, so that the part takes about the time of one
/// thread, which its budget of steps bounds ([`MAX_THREAD_STEPS`]), before
/// any rate of the launch is known. A launch of more groups than
/// [`first_part`] holds runs as several submissions: that many groups
/// first, then as many as [`next_part`] gives.
pub const FIRST_PART_THREADS: u64 = 2048;

/// The thread groups of the first part of a launch of groups of
/// `threads_per_group` threads: [`FIRST_PART_THREADS`] of them, at least
/// one group.
pub fn first_part(threads_per_group: u32) -> u64 {
    (FIRST_PART_THREADS / u64::from(threads_per_group.max(1))).max(1)
}

/// The time one submission of a split launch aims at (#1882, #1937): half
/// of [`SUBMISSION_BOUND_NS`], on the device where the queue writes
/// timestamps ([`SubmissionTime::budget_ns`]). amdgpu, at its default
/// `lockup_timeout`, resets the queue after 2 s of a job and loses the
/// device of the submission after it (B4 of `GZ8-REPORT.md`, F3 of
/// `GZ27-REPORT.md`). #1882 aimed at 250 ms on the host, and parts ran
/// 241 ms on RADV's device (GZ27h2, GZ27j), past the bound. Half the bound
/// leaves room for a part whose groups run up to twice as slow as the
/// groups of the part that sized it.
pub const PART_TARGET_NS: u64 = SUBMISSION_BOUND_NS / 2;

/// One part of a split launch: the first thread group and the groups on
/// each axis, the base in the kernel's push constants (GZ28y).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    pub base: [u32; 3],
    pub count: [u32; 3],
}

impl Part {
    /// The thread groups of the part.
    pub fn groups(&self) -> u64 {
        self.count.iter().map(|&c| u64::from(c)).product()
    }
}

/// The part of a dispatch of `groups` thread groups that starts at group
/// `start` (counted with x fastest, then y, then z) and holds at most
/// `max` groups, at least one: whole planes of z when the part starts a
/// plane and one fits, else whole rows of y when it starts a row and one
/// fits, else a run of one row. The parts from 0, each starting where
/// the one before ended, cover every group once.
/// GZ28y: no part has more than [`MAX_GROUPS`] groups on an axis, so a
/// plane or a row longer than that is taken in runs.
pub fn part(groups: [u32; 3], start: u64, max: u64) -> Part {
    let [x, y, z] = groups.map(u64::from);
    let max = max.max(1);
    let most = u64::from(MAX_GROUPS);
    let (sx, sy, sz) = (start % x, start / x % y, start / (x * y));
    let to_u32 = |v: u64| u32::try_from(v).expect("a count of the grid");
    let (base, count) = if sx == 0 && sy == 0 && x <= most && y <= most && x * y <= max {
        let planes = (max / (x * y)).min(z - sz).min(most);
        ([0, 0, sz], [x, y, planes])
    } else if sx == 0 && x <= most && x <= max {
        let rows = (max / x).min(y - sy).min(most);
        ([0, sy, sz], [x, rows, 1])
    } else {
        ([sx, sy, sz], [max.min(x - sx).min(most), 1, 1])
    };
    Part {
        base: base.map(to_u32),
        count: count.map(to_u32),
    }
}

/// The most groups of the next part of a split launch, after a part of
/// `groups` groups whose submission took `took`: as many as
/// [`PART_TARGET_NS`] holds at that rate, at least one and at most eight
/// times `groups`, so that one fast part does not size a part that runs
/// far past the target. #1937: the rate is the device's
/// ([`SubmissionTime::budget_ns`]), as for the budget of steps, and the
/// host's only where the queue writes no timestamps: the host's time also
/// holds the driver's start-up, which is outside the job.
pub fn next_part(groups: u64, took: SubmissionTime) -> u64 {
    let took_ns = took.budget_ns();
    let rate = u128::from(groups) * u128::from(PART_TARGET_NS) / u128::from(took_ns.max(1));
    (rate.min(u128::from(groups) * 8) as u64).max(1)
}

/// The most steps a thread of a kernel may take in one submission, and
/// its budget at the first (#1882, `translate::PUSH_BUDGET`): a pass
/// through a loop counts its instructions, and a load, store, atomic or
/// sample among them
/// [`translate::MEMORY_STEPS`](vmlab_hv_agx::translate::MEMORY_STEPS). A
/// launch of one thread that loops cannot be split into parts; this bounds
/// it. A thread of a draw has the same most (#1889). An access that walks the address table took about 300 ns on RADV
/// (G2 of `GZ27-REPORT.md`, 570 ns a pass of a load and a store), about
/// 9 ns a step. #1916: at that rate a thread whose every step is such an
/// access stops after about 79 ms, under [`SUBMISSION_BOUND_NS`], so that
/// the first submission of a device, which no rate has sized yet, holds
/// the bound in its job too (G16 of GZ27i: 2^23 steps took 35 ms on
/// RADV's device, about 4.2 ns a step, so the 2^25 steps of GZ27h took
/// about 140 ms of the 612 ms of its first submission on the host).
/// dEQP's copy of 16 MiB needs about 300 million steps: its thread saves
/// itself at the budget and goes on in the next submission (#1912).
pub const MAX_THREAD_STEPS: u64 = 1 << 23;

/// The time a submission in which a thread ran out of its steps is held
/// to on the device (#1882, #1928): a twentieth of amdgpu's
/// `lockup_timeout` of 2 s, which times the job on the device.
pub const SUBMISSION_BOUND_NS: u64 = 100_000_000;

/// The time of one submission (#1928): on the host, from the call that
/// submits it to the end of the wait for its fence, and on the device,
/// between the timestamps at the start and the end of its command buffer,
/// where the queue writes timestamps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubmissionTime {
    pub host_ns: u64,
    pub device_ns: Option<u64>,
}

impl SubmissionTime {
    /// The time that sizes the next budget ([`next_budget`]) and the next
    /// part of a split launch ([`next_part`], #1937): the device's, which is the job's alone, else the host's. The host's
    /// also holds what the driver does before and after the job: on RADV
    /// about 340 ms of start-up in the first submission of a device,
    /// whose job took 35 ms (G16 of GZ27i).
    pub fn budget_ns(self) -> u64 {
        self.device_ns.unwrap_or(self.host_ns)
    }

    /// The time of a render whose submission of this time came after those
    /// of `before` (G448).
    pub fn after(self, before: Self) -> Self {
        Self {
            host_ns: self.host_ns.saturating_add(before.host_ns),
            device_ns: self
                .device_ns
                .zip(before.device_ns)
                .map(|(a, b)| a.saturating_add(b)),
        }
    }
}

/// The nanoseconds between two timestamps of the device (#1928, F2 of
/// #1916's review), `start` and `end` in ticks of `tick_ns` of which the
/// low `valid_bits` are valid (`timestampValidBits` of the queue's
/// family): the ticks are masked to those bits before the difference,
/// which is taken modulo 2^`valid_bits`, so that a counter that wraps
/// between the two still gives the time between them.
pub fn device_ns(start: u64, end: u64, valid_bits: u32, tick_ns: f64) -> u64 {
    let mask = if valid_bits >= 64 {
        u64::MAX
    } else {
        (1u64 << valid_bits) - 1
    };
    let ticks = (end & mask).wrapping_sub(start & mask) & mask;
    (ticks as f64 * tick_ns) as u64
}

/// The budget for the next submission, after one under `budget` that took
/// `took_ns` ([`SubmissionTime::budget_ns`]) and in which a thread ran out
/// of steps or not (`refused`), at most `most` and at least one step
/// (#1882, #1889). The budget is a thread's steps for a kernel
/// ([`MAX_THREAD_STEPS`]) and the steps of all the threads of a render for
/// the draws ([`MAX_RENDER_STEPS`]).
///
/// - A refused submission ran for its whole budget, so the next budget is
///   what [`SUBMISSION_BOUND_NS`] holds at that rate.
/// - A submission with no refusal in less than half the bound doubles the
///   budget, so that a budget a slow submission made small grows back. It
///   says nothing of the rate of a loop, so the budget grows by no more
///   than twice a submission and never past `most`, the budget a device
///   starts with: a thread that runs its whole budget is refused, which
///   sizes the budget again from its rate.
/// - A submission with no refusal that took longer leaves the budget.
///
/// The first submission of a device has no rule of its own (#1928): its
/// time on the device is its job's, as every other's is.
pub fn next_budget(budget: u64, most: u64, took_ns: u64, refused: bool) -> u64 {
    let budget = budget.clamp(1, most.max(1));
    if refused {
        let sized =
            u128::from(budget) * u128::from(SUBMISSION_BOUND_NS) / u128::from(took_ns.max(1));
        return (sized.min(u128::from(most)) as u64).max(1);
    }
    if took_ns <= SUBMISSION_BOUND_NS / 2 {
        return budget.saturating_mul(2).min(most);
    }
    budget
}

/// The most bytes of the save area of one launch whose threads save
/// themselves past their budget and resume in the next submission (#1912,
/// `translate::PUSH_SAVE`, GR8): a record for each thread of the grid.
pub const MAX_SAVE_BYTES: u64 = 64 << 20;

/// The most submissions one part of a launch may continue in (#1912): a
/// thread that still loops after them is refused by name. A second bound
/// under the job's deadline in host time (`queue::JOB_DEADLINE_NS`, GD32
/// and GQ18 of GS1), which stops a job first unless its submissions
/// average under 2.4 ms. dEQP's copy of 16 MiB needs about ten on lavapipe
/// and thirty on RADV.
pub const MAX_RESUMES: u32 = 4096;

/// The bytes of the save area of a launch of `global` threads whose
/// records are `record_bytes` each (#1912): `None` when the kernel cannot
/// save its threads or the area would pass [`MAX_SAVE_BYTES`], and its
/// threads are then refused past their budget as before.
pub fn save_bytes(global: [u32; 3], record_bytes: u32) -> Option<u64> {
    if record_bytes == 0 {
        return None;
    }
    let threads = global
        .iter()
        .try_fold(1u64, |n, &g| n.checked_mul(u64::from(g)))?;
    let bytes = threads.checked_mul(u64::from(record_bytes))?;
    (bytes != 0 && bytes <= MAX_SAVE_BYTES).then_some(bytes)
}

/// The most steps all the threads of the draws of one render may take
/// (#1889): the budget of a render, which the render's count bounds
/// ([`render_chunk_limit`], #1908). A draw cannot be split into parts as a
/// launch is. GD28 of GZ31y: each thread of the draws may take
/// [`MAX_THREAD_STEPS`], not a share of this by pixels, because a draw
/// that covers few of the render's pixels would be refused by the share
/// long before the render had taken its budget. With every pixel covered,
/// a share by pixels times the pixels was this same budget, so the share
/// bounded no submission that the count does not bound.
pub const MAX_RENDER_STEPS: u64 = 1 << 32;

/// The environment variable of vmlab-hv that pins the budget of a render's
/// steps (GZ32a, GU25): a measurement of the device time of a render at a
/// budget it chose. Unset, the budget starts at [`MAX_RENDER_STEPS`] and
/// [`next_budget`] sizes it after each render. Set, every render of the
/// device runs under [`pinned_render_steps`] of it and no render sizes it.
pub const RENDER_STEPS_ENV: &str = "VMLAB_HV_AGX_RENDER_STEPS";

/// The pinned budget of a render's steps from the value of
/// [`RENDER_STEPS_ENV`] (GZ32a): a decimal count of steps, held to one
/// step at least and [`MAX_RENDER_STEPS`] at most, else `None`.
pub fn pinned_render_steps(value: Option<&str>) -> Option<u64> {
    let steps: u64 = value?.trim().parse().ok()?;
    Some(steps.clamp(1, MAX_RENDER_STEPS))
}

/// The limit of the render's count of steps that the draws' threads add to
/// (#1908, `translate::DRAW_STATUS_LIMIT`), in chunks of
/// `1 << translate::RENDER_CHUNK_SHIFT` steps: the budget of the render,
/// at least one chunk. The count bounds the steps of the render whatever
/// its invocations, its overdraw and the pixels its draws cover, to this
/// limit and the steps that each invocation does not count, those after its
/// last report. A refusal by the count has taken the whole budget, which
/// [`next_budget`] assumes (GD28 of GZ31y).
pub fn render_chunk_limit(render_steps: u64) -> u32 {
    let chunks = render_steps >> vmlab_hv_agx::translate::RENDER_CHUNK_SHIFT;
    u32::try_from(chunks).unwrap_or(u32::MAX).max(1)
}

/// The render's count of chunks (#1916): the 32-bit count at
/// `translate::DRAW_STATUS_COUNT` and its carry at
/// `translate::DRAW_STATUS_CARRY`, the high half, as one count. A render
/// whose threads added 2^32 chunks or more is past every limit
/// [`render_chunk_limit`] gives, where the low half alone could have
/// wrapped under it.
pub fn render_count(count: u32, carry: u32) -> u64 {
    u64::from(carry) << 32 | u64::from(count)
}

/// The most submissions the parts of one render may take (GD29 of GZ32l,
/// design row GZ31t, GQ14 answered O1 by the operator, when each part was a
/// submission of its own; several share one since G2120): a job whose render
/// needs more is refused by name. As [`MAX_RESUMES`] for a kernel, a second bound under
/// the job's deadline in host time (`queue::JOB_DEADLINE_NS`, GD32; GQ18
/// of GS1 keeps 4,096), which stops a render first unless its
/// submissions average under 2.4 ms.
pub const MAX_RENDER_PARTS: u32 = 4096;

/// One part of a render that runs in parts by screen regions (GD29 of
/// GZ32l): a rectangle of the render area, in pixels, on every layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Region {
    /// The pixels of the region.
    pub fn pixels(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }

    /// `(x, y, width, height)` cut to the region: the scissor of a draw in
    /// a part (GD29). A rectangle that the region does not meet is empty,
    /// at the region's corner.
    pub fn clip(&self, rect: (i32, i32, u32, u32)) -> (i32, i32, u32, u32) {
        let (x, y, w, h) = (
            i64::from(rect.0),
            i64::from(rect.1),
            i64::from(rect.2),
            i64::from(rect.3),
        );
        let (rx, ry) = (i64::from(self.x), i64::from(self.y));
        let (rx1, ry1) = (rx + i64::from(self.width), ry + i64::from(self.height));
        let x0 = x.clamp(rx, rx1);
        let y0 = y.clamp(ry, ry1);
        let x1 = (x + w).clamp(x0, rx1);
        let y1 = (y + h).clamp(y0, ry1);
        let to = |v: i64| i32::try_from(v).expect("a coordinate of the region");
        let len = |v: i64| u32::try_from(v).expect("a size of the region");
        (to(x0), to(y0), len(x1 - x0), len(y1 - y0))
    }
}

/// What is left of the area of a render in parts (GD29 of GZ32l): regions that
/// do not overlap, the next one last.
#[derive(Clone, Debug)]
pub struct Area(Vec<Region>);

impl Area {
    /// The whole area of a render of `extent` pixels.
    pub fn new(extent: (u32, u32)) -> Self {
        Self(vec![Region {
            x: 0,
            y: 0,
            width: extent.0.max(1),
            height: extent.1.max(1),
        }])
    }

    /// Whether no part is left.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Take the next part, of at most `max` pixels and at least one. The parts
    /// cover every pixel of the area once, from the top down.
    ///
    /// Eight or more whole rows of what is next where `max` holds them, else a
    /// block about as wide as high (G2120, card #3561). The device shades
    /// blocks of 2 by 2 pixels, so a part of one row costs twice its pixels.
    /// And the threads that take many steps are mostly near each other: a run
    /// within one row holds few of them, and the device is almost empty while
    /// it waits for the longest one.
    pub fn take(&mut self, max: u64) -> Option<Region> {
        // The edges of the device's quads and of its coarser blocks.
        let even = |n: u64| match n {
            8.. => n & !7,
            2.. => n & !1,
            _ => 1,
        };
        let next = self.0.pop()?;
        let max = max.max(1);
        if next.pixels() <= max {
            return Some(next);
        }
        let (w, h) = (u64::from(next.width), u64::from(next.height));
        let rows = max / w;
        let (width, height) = if rows >= 8 {
            (w, even(rows).min(h))
        } else {
            let height = even(max.isqrt()).min(h);
            (even(max / height).min(w), height)
        };
        // No more than the sizes of `next`.
        let (width, height) = (width as u32, height as u32);
        if height < next.height {
            self.0.push(Region {
                y: next.y + height,
                height: next.height - height,
                ..next
            });
        }
        if width < next.width {
            self.0.push(Region {
                x: next.x + width,
                width: next.width - width,
                height,
                ..next
            });
        }
        Some(Region {
            width,
            height,
            ..next
        })
    }

    /// Give back `parts`, the last ones that were taken, in their order.
    pub fn give_back(&mut self, parts: &[Region]) {
        self.0.extend(parts.iter().rev());
    }
}

/// The most pixels of one part of a probe of computed textures (G2511, card
/// #3648): a probe over fewer runs whole. Only a loop counts steps, so nothing
/// says how long the straight code of a program with hundreds of thousands of words
/// takes, and a host's driver ends a submission of a few seconds with the device.
/// A part of such a program takes some 14 ms on RADV however few pixels it has, so
/// the parts of a probe do not start small as those of a render do ([`first_render_part`]):
/// one of 840 by 838 pixels took 36 ms whole and 394 ms in 28 parts.
pub const MAX_PROBE_PART_PIXELS: u64 = 1 << 17;

/// The most pixels of a render with a memory barrier and no write that runs whole
/// first (G2650, card #3641): each holds 4096 steps of [`MAX_RENDER_STEPS`]. One
/// of 3840 by 2160 pixels with a long loop was refused after 170 ms and ran again.
pub const MAX_BARRIER_PIXELS: u64 = 1 << 20;

/// The pixels of the first part of a render in parts (GD30 of GZ32l): as
/// many as `budget`, the steps of a render, holds at
/// [`MAX_THREAD_STEPS`] a pixel, at least one: 512 at
/// [`MAX_RENDER_STEPS`]. With no overdraw the count of the render cannot
/// refuse it, because no thread takes more than [`MAX_THREAD_STEPS`].
pub fn first_render_part(budget: u64) -> u64 {
    (budget / MAX_THREAD_STEPS).max(1)
}

/// The most steps one thread of a render took, from the word of the most
/// chunks one thread reached (`translate::DRAW_STATUS_MOST`, GD30 of
/// GZ32l): fewer than those of its next report
/// (`translate::RENDER_REPORT_CHUNKS`), because it does not count the steps
/// after its last one.
pub fn thread_most_steps(chunks: u32) -> u64 {
    let (chunks, every) = (
        u64::from(chunks),
        vmlab_hv_agx::translate::RENDER_REPORT_CHUNKS,
    );
    let next = match chunks < u64::from(every) {
        true => (chunks + 1).next_power_of_two(),
        false => (chunks + 1).next_multiple_of(u64::from(every)),
    };
    next << vmlab_hv_agx::translate::RENDER_CHUNK_SHIFT
}

/// The pixels of the next part of a render in parts, after a part of
/// `pixels` (GD30 of GZ32l): as many as `budget` holds at twice `most`,
/// the most steps one thread of the render has taken so far
/// ([`thread_most_steps`]), at most eight times `pixels`, as
/// [`next_part`] grows a launch, and at least one.
pub fn next_render_part(pixels: u64, budget: u64, most: u64) -> u64 {
    next_render_part_of(pixels, budget, most, 0)
}

/// The most starts in parts of one render that stores nothing (GD33 of
/// GS1, design row GZ32o): a part refused by the render's count starts
/// the render again in smaller parts, at most this many times in all,
/// then the refusal by name. The fourth start sizes its parts for sixteen
/// times the most steps of one thread ([`render_divisor`]), which holds
/// sixteen layers of overdraw.
pub const MAX_RENDER_STARTS: u32 = 4;

/// The divisor of the parts of the start in parts `start` of a render,
/// counted from 0 (GD33): the parts hold the budget at twice the most
/// steps of one thread at the first start, then four, eight and sixteen
/// times.
pub fn render_divisor(start: u32) -> u64 {
    2u64 << start.min(MAX_RENDER_STARTS)
}

/// The pixels of the first part of the start in parts `start` (GD33):
/// the first start's as [`first_render_part`] sizes it, and each start
/// after a refused part as [`next_render_part_of`] sizes its parts, from
/// `most`, the most steps of one thread so far, which the refused part
/// has raised, at that start's [`render_divisor`]. At least one.
pub fn first_render_part_of(budget: u64, most: u64, start: u32) -> u64 {
    if start == 0 {
        return first_render_part(budget);
    }
    (budget / most.max(1).saturating_mul(render_divisor(start))).max(1)
}

/// [`next_render_part`] at the start in parts `start` (GD33): as many
/// pixels as `budget` holds at `most` times the start's
/// [`render_divisor`], at most eight times `pixels`, and at least one.
pub fn next_render_part_of(pixels: u64, budget: u64, most: u64, start: u32) -> u64 {
    let held = budget / most.max(1).saturating_mul(render_divisor(start));
    held.min(pixels.max(1).saturating_mul(8)).max(1)
}

/// The pixels of a part of a render of `all` pixels whose part before counted
/// no step (G2120, card #3522): it says nothing about the pixels that follow,
/// and a render that stores cannot start again when they cost too much
/// (GD34). [`MAX_RENDER_STEPS`] holds this many at 2^17 steps for each. A
/// larger render gets more, so that it stays in 1024 such parts.
pub fn unmeasured_render_part(all: u64) -> u64 {
    (all / 1024).max(1 << 15)
}

/// The next part of a render of `all` pixels, after a part of `pixels` whose
/// threads reached `chunks` at most: as [`next_render_part_of`] sizes it from
/// them, and at most [`unmeasured_render_part`] when they are 0.
pub fn next_render_part_after(all: u64, pixels: u64, budget: u64, chunks: u32, start: u32) -> u64 {
    let next = next_render_part_of(pixels, budget, thread_most_steps(chunks), start);
    if chunks == 0 {
        next.min(unmeasured_render_part(all))
    } else {
        next
    }
}

/// The most parts of a render in one submission (G2120, card #3561). Each part
/// is some hundred commands of the host.
pub const MAX_PARTS_TOGETHER: usize = 128;

/// The chunks of steps after which the device starts no other part of a
/// submission (G2120): half of `budget`, the steps of a render. One part may
/// take the whole budget, as when it is alone, so a submission takes one and a
/// half at most. That is about 150 ms at the rate of [`SUBMISSION_BOUND_NS`],
/// against the 2 s after which amdgpu resets the queue.
pub fn submission_chunks(budget: u64) -> u32 {
    render_chunk_limit(budget / 2)
}

/// The parts of the next submission of a render, after one of `parts` parts
/// that took `took` (G2120): as many as [`PART_TARGET_NS`] holds at that rate,
/// at most eight times `parts` and [`MAX_PARTS_TOGETHER`], and at least one.
/// The time also bounds what no count holds, the steps short of a chunk.
pub fn next_parts(parts: usize, took: SubmissionTime) -> usize {
    (next_part(parts as u64, took) as usize).min(MAX_PARTS_TOGETHER)
}

/// Take the next parts of a render from `area` for one submission, at most
/// `count` and at least one (G2120). `size` gives the most pixels of a part
/// from the part before it, which is `before` for the first. The part that ends
/// the render is alone, because the write-back's read is in its submission, and
/// the device could stop before it.
pub fn parts_together(
    area: &mut Area,
    count: usize,
    before: Region,
    size: impl Fn(&Region) -> u64,
) -> Vec<Region> {
    let (mut out, mut before) = (Vec::new(), before);
    while out.len() < count.max(1)
        && let Some(next) = area.take(size(&before))
    {
        if area.is_empty() && !out.is_empty() {
            area.give_back(&[next]);
            break;
        }
        out.push(next);
        before = next;
    }
    out
}

fn read_bytes(read: &mut Read, va: u64, len: usize, what: &str) -> Result<Vec<u8>, String> {
    let mut buf = vec![0u8; len];
    read(va, &mut buf).map_err(|e| format!("{what} at {va:#x}: {e}"))?;
    Ok(buf)
}

/// Read and unpack the structure `name` at `va`.
fn word(read: &mut Read, va: u64, name: &'static str) -> Result<Vec<u8>, String> {
    let s = by_name(name);
    let bytes = read_bytes(read, va, s.size, name)?;
    s.unpack(&bytes).map_err(|e| format!("{e}, at {va:#x}"))?;
    Ok(bytes)
}

fn xyz(s: &Unpacked) -> [u32; 3] {
    [s.get("X") as u32, s.get("Y") as u32, s.get("Z") as u32]
}

/// Walk the stream at `va` to its terminate, and give its launches.
pub fn walk(read: &mut Read, va: u64) -> Result<Vec<Launch>, String> {
    let mut at = va;
    let mut stack: Vec<u64> = Vec::new();
    let mut launches = Vec::new();
    for _ in 0..MAX_BLOCKS {
        let head = read_bytes(read, at, 4, "a CDM block")?;
        let kind = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) >> 29;
        match kind {
            block::LAUNCH => {
                if launches.len() == MAX_LAUNCHES {
                    return Err(format!("a CDM stream of more than {MAX_LAUNCHES} launches"));
                }
                let (launch, next) = launch(read, at)?;
                launches.push(launch);
                at = next;
            }
            block::BARRIER => {
                let bytes = word(read, at, "CDM Barrier")?;
                if by_name("CDM Barrier").unpack(&bytes)?.flag("Returns") {
                    return Err(format!(
                        "a CDM barrier at {at:#x} with its Returns bit, which Mesa does not write"
                    ));
                }
                at += 4;
            }
            block::STREAM_LINK => {
                let bytes = word(read, at, "CDM Stream Link")?;
                let s = by_name("CDM Stream Link").unpack(&bytes)?;
                let target = (s.get("Target hi") << 32) | s.get("Target lo");
                if s.flag("With return") {
                    if stack.len() == MAX_DEPTH {
                        return Err(format!("CDM stream links nested deeper than {MAX_DEPTH}"));
                    }
                    stack.push(at + 8);
                }
                at = target;
            }
            block::STREAM_RETURN => {
                word(read, at, "CDM Stream Return")?;
                at = stack
                    .pop()
                    .ok_or_else(|| format!("a CDM stream return at {at:#x} with no call"))?;
            }
            block::STREAM_TERMINATE => {
                // G382 (card #3002, GPU YC26), mark TR: the word after the
                // block's type is not read. No field of Mesa's table is in
                // it, Mesa writes 0, and Apple's driver has more than one
                // value there. Q9 of the operator.
                let first = [&head[..], &[0; 4]].concat();
                let s = by_name("CDM Stream Terminate");
                s.unpack(&first).map_err(|e| format!("{e}, at {at:#x}"))?;
                return Ok(launches);
            }
            _ => return Err(format!("a CDM block of type {kind} at {at:#x}")),
        }
    }
    Err(format!("a CDM stream of more than {MAX_BLOCKS} blocks"))
}

/// The launch of a kernel over the tiles of a pass of `size` pixels (G2561, card
/// #3640), which 13.5 makes the smaller levels of a texture with. `list` has one
/// entry of 64 bits: an address in bits 22 and up, and [`TILE_ENTRY`] below. At
/// the address are the two words that begin a launch, less its mode. A group is
/// a tile, and the threads past the edge of the pass run too. Mark TR: from the
/// commands of our own test program.
pub fn tile_launch(
    read: &mut Read,
    list: u64,
    size: [u32; 2],
    tile: (u32, u32),
) -> Result<Launch, String> {
    let entry = read_bytes(read, list, 8, "the entry of a tile kernel")?;
    let entry = u64::from_le_bytes(entry.try_into().unwrap());
    if entry & ((1 << 22) - 1) != TILE_ENTRY {
        return Err(format!(
            "the entry of a tile kernel at {list:#x} with {:#x} below its address",
            entry & ((1 << 22) - 1)
        ));
    }
    let at = entry >> 22;
    let w0 = word(read, at, "CDM Launch Word 0")?;
    let w1 = word(read, at + 4, "CDM Launch Word 1")?;
    let local = [tile.0, tile.1, 1];
    let global = [
        size[0].next_multiple_of(tile.0),
        size[1].next_multiple_of(tile.1),
        1,
    ];
    check(global, local).map_err(|e| format!("the tile kernel at {at:#x}: {e}"))?;
    Ok(Launch {
        at,
        counts: ShaderCounts::read(&by_name("CDM Launch Word 0").unpack(&w0)?),
        pipeline: by_name("CDM Launch Word 1").unpack(&w1)?.get("Pipeline"),
        size: Size::Direct { global, local },
    })
}

/// What an entry of a tile list holds below the address, for a tile kernel.
const TILE_ENTRY: u64 = 0x202e;

/// A launch at `at`, and where the next block is.
fn launch(read: &mut Read, at: u64) -> Result<(Launch, u64), String> {
    let w0 = word(read, at, "CDM Launch Word 0")?;
    let w0 = by_name("CDM Launch Word 0").unpack(&w0)?;
    let w1 = word(read, at + 4, "CDM Launch Word 1")?;
    let pipeline = by_name("CDM Launch Word 1").unpack(&w1)?.get("Pipeline");
    let mut next = at + 8;
    let local = |read: &mut Read, next: &mut u64| -> Result<[u32; 3], String> {
        let w = word(read, *next, "CDM Local size")?;
        *next += 12;
        Ok(xyz(&by_name("CDM Local size").unpack(&w)?))
    };
    let indirect = |read: &mut Read, next: &mut u64| -> Result<u64, String> {
        let w = word(read, *next, "CDM Indirect")?;
        *next += 8;
        let s = by_name("CDM Indirect").unpack(&w)?;
        Ok((s.get("Address hi") << 32) | s.get("Address lo"))
    };
    let size = match w0.get("Mode") {
        mode::DIRECT => {
            let w = word(read, next, "CDM Global size")?;
            next += 12;
            let global = xyz(&by_name("CDM Global size").unpack(&w)?);
            Size::Direct {
                global,
                local: local(read, &mut next)?,
            }
        }
        mode::INDIRECT_GLOBAL => {
            let va = indirect(read, &mut next)?;
            Size::IndirectGlobal {
                va,
                local: local(read, &mut next)?,
            }
        }
        // The table holds the mode to its three names.
        _ => Size::IndirectLocal {
            va: indirect(read, &mut next)?,
        },
    };
    let launch = Launch {
        at,
        counts: ShaderCounts::read(&w0),
        pipeline,
        size,
    };
    // A direct launch is checked now; an indirect one when its words are
    // read.
    if let Size::Direct { global, local } = size {
        check(global, local).map_err(|e| format!("the launch at {at:#x}: {e}"))?;
    }
    Ok((launch, next))
}

/// The grid of `launch`: a direct launch's sizes, an indirect launch's
/// words read from guest memory now, both checked (GD10, GR8).
pub fn grid(read: &mut Read, launch: &Launch) -> Result<Grid, String> {
    let at = launch.at;
    let words = |read: &mut Read, va: u64, n: usize| -> Result<Vec<u32>, String> {
        let bytes = read_bytes(read, va, n * 4, "the words of an indirect launch")?;
        Ok(bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| u32::from_le_bytes(*c))
            .collect())
    };
    let (global, local) = match launch.size {
        Size::Direct { global, local } => (global, local),
        Size::IndirectGlobal { va, local } => {
            let groups = words(read, va, 3)?;
            let mut global = [0u32; 3];
            for d in 0..3 {
                global[d] = groups[d].checked_mul(local[d]).ok_or_else(|| {
                    format!(
                        "the launch at {at:#x}: {} groups of {} threads on one axis",
                        groups[d], local[d]
                    )
                })?;
            }
            (global, local)
        }
        Size::IndirectLocal { va } => {
            let w = words(read, va, 6)?;
            ([w[0], w[1], w[2]], [w[3], w[4], w[5]])
        }
    };
    check(global, local).map_err(|e| format!("the launch at {at:#x}: {e}"))
}

/// The limits of a grid (GR8, GH7).
fn check(global: [u32; 3], local: [u32; 3]) -> Result<Grid, String> {
    if local.contains(&0) {
        return Err(format!("a local size of {local:?}"));
    }
    let threads = local
        .iter()
        .fold(1u64, |n, &l| n.saturating_mul(u64::from(l)));
    if threads > u64::from(MAX_LOCAL) {
        return Err(format!(
            "a thread group of {threads} threads, more than {MAX_LOCAL}"
        ));
    }
    let grid = Grid { global, local };
    // GZ28y: more than the host's groups on an axis run in parts (`part`).
    let groups = grid.groups().iter().fold(1u128, |n, &g| n * u128::from(g));
    if groups > u128::from(MAX_LAUNCH_GROUPS) {
        return Err(format!(
            "{groups} thread groups ({:?}), more than {MAX_LAUNCH_GROUPS}",
            grid.groups()
        ));
    }
    Ok(grid)
}
