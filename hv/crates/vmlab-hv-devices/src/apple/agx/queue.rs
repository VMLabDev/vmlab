//! The channels, work queues and jobs of the M1's GPU firmware at 13.5
//! (phase asahi GS1, GP-a steps 4 to 6, card GZ3 of
//! `hv/docs/plans/phase-asahi/GS1-GPU.md`): the pipe channels the driver
//! kicks (GF7), the work queues they name (GF8), the five commands the
//! driver queues, the microsequence of each job with an interpreter of its
//! ten operations (GF9), the stamps and timestamps a job writes, the `Flag`
//! event that says so, and the flush requests of the firmware control
//! channel (GP-a step 5). The renderer behind the start operations is a
//! seam ([`Renderer`]): this card's draws nothing ([`NullRenderer`]), and
//! GZ5 brings one that does.
//!
//! Sources: GW1, the Asahi fork at `asahi-7.3.4-2`: `fw/channels.rs` (the
//! pipe message, `FwCtlMsg`, the event messages and their tags),
//! `channel.rs` (which side moves which pointer), `fw/workqueue.rs` (the
//! command types, `Barrier`, `RingState`, `QueueInfo`), `workqueue.rs`
//! (what the driver reads back: the done pointer and the stamps),
//! `fw/microseq.rs` (the operations and their fields), `fw/vertex.rs`,
//! `fw/fragment.rs`, `fw/compute.rs`, `fw/buffer.rs` and `fw/job.rs` (the
//! commands and `JobMeta`), `fw/types.rs` and `object.rs` (pointers and
//! `U64` are of alignment 1), `event.rs` (128 stamp slots, stamps that
//! count in steps of 0x100), `queue/render.rs` and `queue/mod.rs` (the
//! microsequence of a render job, and that the fragment queue is kicked
//! before the vertex queue), `mmu.rs` (the flush slots and their states)
//! and `gpu.rs` (the doorbells). Read for facts under D3, nothing copied:
//! each offset below is ours, counted from the order, the types and the
//! versions of the fields there for G13 at 13.5 (GD2).
//!
//! Every address a guest gives goes through the UAT walkers with bounds,
//! and every count has a limit (GR8). A command or an operation that the
//! driver does not emit is refused by name (GD8): the job is taken with no
//! effect and one line says why. The error conversation (`ChannelError`,
//! `Fault`, `Timeout`) is GZ4's.

use super::initdata::Ring;
use super::uat::{Fault, Handoff, KernelVm, UserVm, handoff};

/// The stamp slots of the event manager (`event.rs`).
pub const STAMP_SLOTS: u32 = 128;
/// The work queues the firmware keeps track of at once: more is refused.
pub const MAX_QUEUES: usize = 256;
/// The largest ring of a work queue the model walks.
pub const MAX_RING: u32 = 0x1_0000;
/// The largest microsequence the model reads.
pub const MAX_MICROSEQ: u32 = 0x4000;

/// A message of a pipe channel, `RunWorkQueueMsg`.
pub mod pipe {
    pub const PIPE_TYPE: u64 = 0x00;
    pub const WORK_QUEUE: u64 = 0x04;
    pub const WPTR: u64 = 0x0c;
    pub const EVENT_SLOT: u64 = 0x10;
    pub const IS_NEW: u64 = 0x14;
    pub const SIZE: u64 = 0x30;
    /// The pipe types, which are also the low two bits of a pipe doorbell.
    pub const VERTEX: u32 = 0;
    pub const FRAGMENT: u32 = 1;
    pub const COMPUTE: u32 = 2;
}

/// `QueueInfo` of G13 at 13.5, and the `RingState` it points to.
pub mod queue_info {
    pub const STATE: u64 = 0x00;
    pub const RING: u64 = 0x08;
    pub const SIZE: u64 = 0xb8;
    /// `RingState`: each word in its own block of 0x10.
    pub const GPU_DONEPTR: u64 = 0x00;
    pub const GPU_RPTR: u64 = 0x30;
    pub const CPU_WPTR: u64 = 0x40;
    pub const RB_SIZE: u64 = 0x50;
    pub const RING_STATE_SIZE: u64 = 0x70;
}

/// The command types (`CommandType`), the 32-bit tag at the start of each
/// command.
pub mod command {
    pub const RUN_VERTEX: u32 = 0;
    pub const RUN_FRAGMENT: u32 = 1;
    pub const RUN_BLITTER: u32 = 2;
    pub const RUN_COMPUTE: u32 = 3;
    pub const BARRIER: u32 = 4;
    pub const INIT_BUFFER: u32 = 6;
}

/// The fields of the commands of G13 at 13.5 that the model reads.
pub mod layout {
    /// `RunVertex`.
    pub mod vertex {
        pub const VM_SLOT: u64 = 0x0c;
        pub const JOB_PARAMS1: u64 = 0x40;
        pub const MICROSEQUENCE: u64 = 0x474;
        pub const MICROSEQUENCE_SIZE: u64 = 0x47c;
        pub const META: u64 = 0x56c;
        pub const SIZE: u64 = 0x608;
        /// `vdm_ctrl_stream_base` within `JobParameters1`.
        pub const VDM_CTRL_STREAM_BASE: u64 = 0x90;
    }
    /// `RunFragment`.
    pub mod fragment {
        pub const VM_SLOT: u64 = 0x0c;
        pub const MICROSEQUENCE: u64 = 0x14;
        pub const MICROSEQUENCE_SIZE: u64 = 0x1c;
        pub const JOB_PARAMS1: u64 = 0x80;
        pub const META: u64 = 0x8d0;
        pub const SIZE: u64 = 0x96c;
        /// Within `JobParameters1` (GZ5): `aux_fb_info`'s width and height,
        /// which follow `isp_ctl` and `unk2` at 0x30, and
        /// `usc_exec_base_isp`, the base of the USC addresses. With
        /// `AuxFBInfo::unk3` (13.0B4 and later) the structure is 0x348.
        pub const WIDTH: u64 = 0x38;
        pub const HEIGHT: u64 = 0x3c;
        pub const USC_EXEC_BASE: u64 = 0x140;
        /// Within `JobParameters2`: `eot_usc`, the end-of-tile program's
        /// USC words, relative to `usc_exec_base_isp`.
        pub const EOT_USC: u64 = 0x04;
    }
    /// `RunCompute`.
    pub mod compute {
        pub const VM_SLOT: u64 = 0x10;
        pub const JOB_PARAMS1: u64 = 0x70;
        pub const MICROSEQUENCE: u64 = 0x1f0;
        pub const MICROSEQUENCE_SIZE: u64 = 0x1f8;
        pub const META: u64 = 0x284;
        pub const SIZE: u64 = 0x31c;
        /// `cdm_ctrl_stream_base` within `JobParameters1`.
        pub const CDM_CTRL_STREAM_BASE: u64 = 0x08;
    }
    /// `Barrier`.
    pub mod barrier {
        pub const WAIT_STAMP: u64 = 0x04;
        pub const WAIT_VALUE: u64 = 0x0c;
        pub const WAIT_SLOT: u64 = 0x10;
        pub const SIZE: u64 = 0x40;
    }
    /// `InitBuffer`.
    pub mod init_buffer {
        pub const SIZE: u64 = 0x20;
    }
    /// `JobMeta`, inside each run command.
    pub mod meta {
        pub const STAMP: u64 = 0x04;
        pub const FW_STAMP: u64 = 0x0c;
        pub const STAMP_VALUE: u64 = 0x14;
        pub const STAMP_SLOT: u64 = 0x18;
        pub const SIZE: u64 = 0x2c;
    }
}

/// The operations of a microsequence (`OpCode`): the low byte of each
/// operation's 32-bit header, and the size of each.
pub mod op {
    pub const WAIT_FOR_IDLE: u32 = 0x01;
    pub const WAIT_FOR_IDLE2: u32 = 0x02;
    pub const RETIRE_STAMP: u32 = 0x18;
    pub const TIMESTAMP: u32 = 0x19;
    pub const START_VERTEX: u32 = 0x22;
    pub const FINALIZE_VERTEX: u32 = 0x23;
    pub const START_FRAGMENT: u32 = 0x24;
    pub const FINALIZE_FRAGMENT: u32 = 0x25;
    pub const START_COMPUTE: u32 = 0x29;
    pub const FINALIZE_COMPUTE: u32 = 0x2a;

    /// The size of operation `code`, or `None` for one the driver does
    /// not emit.
    pub fn size(code: u32) -> Option<u64> {
        Some(match code {
            WAIT_FOR_IDLE | WAIT_FOR_IDLE2 | RETIRE_STAMP => 4,
            TIMESTAMP => 0x3c,
            START_VERTEX => 0x18c,
            FINALIZE_VERTEX => 0x84,
            START_FRAGMENT => 0x1ac,
            FINALIZE_FRAGMENT => 0xb4,
            START_COMPUTE => 0x16c,
            FINALIZE_COMPUTE => 0x7c,
            _ => return None,
        })
    }

    /// The fields the model reads.
    pub mod start_vertex {
        pub const JOB_PARAMS1: u64 = 0x0c;
        pub const VM_SLOT: u64 = 0x34;
        pub const ATTACHMENTS: u64 = 0x70;
    }
    pub mod start_fragment {
        pub const JOB_PARAMS2: u64 = 0x04;
        pub const JOB_PARAMS1: u64 = 0x0c;
        pub const VM_SLOT: u64 = 0x4c;
        pub const ATTACHMENTS: u64 = 0x94;
    }
    pub mod start_compute {
        pub const JOB_PARAMS1: u64 = 0x0c;
        pub const VM_SLOT: u64 = 0x24;
        pub const ATTACHMENTS: u64 = 0x4c;
    }
    pub mod finalize_vertex {
        pub const FW_STAMP: u64 = 0x3c;
        pub const STAMP_VALUE: u64 = 0x44;
    }
    pub mod finalize_fragment {
        pub const FW_STAMP: u64 = 0x0c;
        pub const STAMP_VALUE: u64 = 0x14;
    }
    pub mod finalize_compute {
        pub const FW_STAMP: u64 = 0x28;
        pub const STAMP_VALUE: u64 = 0x30;
    }
    pub mod timestamp {
        /// Bit 31 of the header: the start of a job, else its end.
        pub const START: u32 = 1 << 31;
        pub const COMMAND_TIME: u64 = 0x04;
        pub const UPDATE_TS: u64 = 0x14;
        pub const USER_TS_POINTERS: u64 = 0x24;
    }
    /// The attachment list of a start operation: 16 of an address, a
    /// size and two half words, then the count.
    pub const ATTACHMENT_SIZE: u64 = 0x10;
    pub const MAX_ATTACHMENTS: u32 = 16;
    pub const ATTACHMENTS_COUNT: u64 = 0x100;
}

/// The firmware control channel's message, `FwCtlMsg`.
pub mod fwctl {
    pub const ADDR: u64 = 0x00;
    pub const SLOT: u64 = 0x0c;
    pub const PAGE_COUNT: u64 = 0x10;
    pub const SIZE: u64 = 0x14;
}

/// The event channel's messages: the tag, then the body.
pub mod event_msg {
    pub const FLAG: u32 = 1;
    pub const FIRING: u64 = 0x04;
}

/// A work queue the driver kicked: its `QueueInfo` and the stamp slot of
/// its event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Queue {
    pub info: u64,
    pub pipe: u32,
    pub event_slot: u32,
}

/// What the firmware keeps of its queues between messages, in a snapshot.
/// The rest of the truth is in guest memory (GD7): the ring positions,
/// the stamps.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct QueueState {
    /// The queues with work, in the order of their first kick.
    #[serde(default)]
    pub queues: Vec<Queue>,
    /// The stamp slots that fired and wait for room in the event channel.
    #[serde(default)]
    pub fired: [u32; 4],
    /// How many jobs of each pipe completed, for the log.
    #[serde(default)]
    pub jobs: [u64; 3],
}

/// A job as the renderer sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Job {
    /// The pipe: [`pipe::VERTEX`], [`pipe::FRAGMENT`] or [`pipe::COMPUTE`].
    pub pipe: u32,
    /// The kernel VA of the command.
    pub command: u64,
    /// The user context of the job.
    pub vm_slot: u32,
    /// The VDM control stream of a vertex job, the CDM stream of a compute
    /// job, as a VA of the context; 0 for a fragment job.
    pub stream: u64,
    /// The attachments of the start operation: a VA of the context and a
    /// size each.
    pub attachments: Vec<(u64, u32)>,
    /// What a fragment job's parameters say of its render pass (GZ5).
    pub fragment: Option<Fragment>,
}

/// The fields of a fragment job's parameters that the renderer needs: the
/// framebuffer's size, and where the end-of-tile program's USC words are,
/// which name the stored render targets (GD6).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Fragment {
    pub width: u32,
    pub height: u32,
    /// `usc_exec_base_isp`: a VA of the context.
    pub usc_base: u64,
    /// `eot_usc`, relative to `usc_base`, with Mesa's flag bits.
    pub eot_usc: u32,
}

/// The renderer behind the start operations. A job is done when the call
/// returns: the model runs one job at a time, in the order of the queues.
pub trait Renderer: Send {
    fn run(&mut self, job: &Job, users: &mut UserVm) -> Result<(), String>;
}

/// The renderer of GZ3: it draws nothing. It checks that every address of
/// the job maps in the job's context, as a renderer that reads them would
/// need, and keeps the jobs it saw for a test.
#[derive(Default)]
pub struct NullRenderer {
    pub jobs: Vec<Job>,
}

/// How many jobs [`NullRenderer`] keeps.
const KEPT_JOBS: usize = 64;

impl Renderer for NullRenderer {
    fn run(&mut self, job: &Job, users: &mut UserVm) -> Result<(), String> {
        let mut checked = Vec::with_capacity(job.attachments.len() + 1);
        if job.stream != 0 {
            checked.push(("the control stream", job.stream));
        }
        for (address, _) in &job.attachments {
            checked.push(("an attachment", *address));
        }
        if self.jobs.len() == KEPT_JOBS {
            self.jobs.remove(0);
        }
        self.jobs.push(job.clone());
        for (what, va) in checked {
            users.translate(job.vm_slot, va).map_err(|fault| {
                format!("{what} at {va:#x} of context {}: {fault}", job.vm_slot)
            })?;
        }
        Ok(())
    }
}

/// What a command came to.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    /// Taken: the queue moves on.
    Done,
    /// It waits (a barrier, or the handoff lock): the queue stays.
    Blocked,
    /// Refused by GD8: taken with no effect, and this says why.
    Refused(String),
}

/// The firmware's side of the job path, over the guest's memory.
pub struct Engine<'a> {
    pub vm: &'a KernelVm,
    pub users: &'a mut UserVm,
    /// The handoff's physical address.
    pub handoff: u64,
    pub renderer: &'a mut dyn Renderer,
    /// Host time in nanoseconds (GX4).
    pub clock: &'a dyn Fn() -> u64,
    /// Lines for the log, one for each refusal or oddity.
    pub notes: Vec<String>,
    /// The jobs of each pipe that completed through this engine.
    pub jobs: [u64; 3],
}

fn fault(what: &str, va: u64) -> impl Fn(Fault) -> String + '_ {
    move |f| format!("{what} at {va:#x}: {f}")
}

/// `EventValue`'s order: `a` is at or past `b`.
pub fn stamp_reached(a: u32, b: u32) -> bool {
    ((a.wrapping_sub(b) as i32) >> 8) >= 0
}

impl Engine<'_> {
    fn note(&mut self, line: String) {
        self.notes.push(line);
    }

    /// A pipe doorbell: `which` is the pipe type in bits 1:0 and the
    /// priority in bits 3:2 (`run_job` of `gpu.rs`). Every message of that
    /// pipe channel names a work queue, which joins the queues with work.
    pub fn pipe_doorbell(&mut self, pipes: &[[Ring; 3]], state: &mut QueueState, which: u64) {
        let (kind, set) = ((which & 3) as usize, (which >> 2) as usize);
        let Some(ring) = pipes.get(set).and_then(|rings| rings.get(kind)).copied() else {
            self.note(format!(
                "a pipe doorbell {which:#x}, which names no pipe channel"
            ));
            return;
        };
        let Some((mut rptr, wptr)) = self.pointers("a pipe channel", &ring, 0x20) else {
            return;
        };
        while rptr != wptr {
            let at = ring.ring + u64::from(rptr) * pipe::SIZE;
            match self.pipe_message(at) {
                Ok(queue) if queue.pipe as usize != kind => self.note(format!(
                    "a pipe message of type {} on the channel of type {kind}",
                    queue.pipe
                )),
                Ok(queue) => self.add_queue(state, queue),
                Err(why) => self.note(why),
            }
            rptr = (rptr + 1) % ring.count;
        }
        if let Err(f) = self.vm.write_u32(ring.state, rptr) {
            self.note(format!("a pipe channel's state does not map: {f}"));
        }
    }

    fn pipe_message(&self, at: u64) -> Result<Queue, String> {
        let read = |offset| {
            self.vm
                .read_u32(at + offset)
                .map_err(fault("a pipe message", at))
        };
        let info = self
            .vm
            .read_u64(at + pipe::WORK_QUEUE)
            .map_err(fault("a pipe message", at))?;
        let queue = Queue {
            info,
            pipe: read(pipe::PIPE_TYPE)?,
            event_slot: read(pipe::EVENT_SLOT)?,
        };
        if queue.pipe > pipe::COMPUTE {
            return Err(format!("a pipe message of type {}", queue.pipe));
        }
        if queue.event_slot >= STAMP_SLOTS {
            return Err(format!(
                "a pipe message with event slot {}",
                queue.event_slot
            ));
        }
        Ok(queue)
    }

    fn add_queue(&mut self, state: &mut QueueState, queue: Queue) {
        if let Some(known) = state.queues.iter_mut().find(|q| q.info == queue.info) {
            *known = queue;
        } else if state.queues.len() >= MAX_QUEUES {
            self.note(format!(
                "a work queue at {:#x} past the {MAX_QUEUES} the model keeps",
                queue.info
            ));
        } else {
            state.queues.push(queue);
        }
    }

    /// The firmware's read pointer and the driver's write pointer of a
    /// channel whose write pointer is at `wptr_at` of its state, both
    /// inside the ring.
    fn pointers(&mut self, what: &str, ring: &Ring, wptr_at: u64) -> Option<(u32, u32)> {
        let read = self
            .vm
            .read_u32(ring.state)
            .and_then(|r| Ok((r, self.vm.read_u32(ring.state + wptr_at)?)));
        match read {
            Ok((r, w)) if r < ring.count && w < ring.count => Some((r, w)),
            Ok((r, w)) => {
                self.note(format!(
                    "{what}'s pointers {r} and {w} are past its {} messages",
                    ring.count
                ));
                None
            }
            Err(f) => {
                self.note(format!("{what}'s state does not map: {f}"));
                None
            }
        }
    }

    /// Run every queue with work until none moves: a barrier that waits
    /// for another queue's stamp lets the others run first.
    pub fn run(&mut self, state: &mut QueueState) {
        loop {
            let mut moved = false;
            let mut keep = Vec::with_capacity(state.queues.len());
            for queue in std::mem::take(&mut state.queues) {
                match self.run_queue(&queue, &mut state.fired) {
                    Ok((steps, empty)) => {
                        moved |= steps > 0;
                        if !empty {
                            keep.push(queue);
                        }
                    }
                    Err(why) => self.note(why),
                }
            }
            state.queues = keep;
            if !moved {
                break;
            }
        }
    }

    /// Run one queue's commands from the firmware's read pointer to the
    /// driver's write pointer, or to the first that waits. How many it
    /// took, and whether the queue is empty after.
    fn run_queue(&mut self, queue: &Queue, fired: &mut [u32; 4]) -> Result<(u32, bool), String> {
        let info = queue.info;
        let ring_state = self
            .vm
            .read_u64(info + queue_info::STATE)
            .map_err(fault("a work queue", info))?;
        let ring = self
            .vm
            .read_u64(info + queue_info::RING)
            .map_err(fault("a work queue", info))?;
        let read = |offset| {
            self.vm
                .read_u32(ring_state + offset)
                .map_err(fault("a work queue's ring state", ring_state))
        };
        let size = read(queue_info::RB_SIZE)?;
        let mut rptr = read(queue_info::GPU_RPTR)?;
        let wptr = read(queue_info::CPU_WPTR)?;
        if size == 0 || size > MAX_RING || rptr >= size || wptr >= size {
            return Err(format!(
                "a work queue at {info:#x} with a ring of {size} and pointers {rptr} and {wptr}"
            ));
        }
        let mut steps = 0;
        while rptr != wptr {
            let slot = ring + u64::from(rptr) * 8;
            let command = self
                .vm
                .read_u64(slot)
                .map_err(fault("a work queue's ring", slot))?;
            match self.command(queue, command, fired) {
                Step::Blocked => break,
                Step::Done => {}
                Step::Refused(why) => self.note(why),
            }
            rptr = (rptr + 1) % size;
            steps += 1;
            // The driver frees a command's ring entry by the done pointer.
            for offset in [queue_info::GPU_RPTR, queue_info::GPU_DONEPTR] {
                self.vm
                    .write_u32(ring_state + offset, rptr)
                    .map_err(fault("a work queue's ring state", ring_state))?;
            }
        }
        Ok((steps, rptr == wptr))
    }

    fn command(&mut self, queue: &Queue, command: u64, fired: &mut [u32; 4]) -> Step {
        let tag = match self.vm.read_u32(command) {
            Ok(tag) => tag,
            Err(f) => return Step::Refused(format!("a command at {command:#x}: {f}")),
        };
        let fits = matches!(
            (queue.pipe, tag),
            (pipe::VERTEX, command::RUN_VERTEX | command::INIT_BUFFER)
                | (pipe::FRAGMENT, command::RUN_FRAGMENT)
                | (pipe::COMPUTE, command::RUN_COMPUTE)
        );
        match tag {
            command::BARRIER => self.barrier(command),
            // The tiler's buffers are the firmware's business, and the
            // model does not tile (GD3, GX3).
            command::INIT_BUFFER if fits => Step::Done,
            command::RUN_VERTEX | command::RUN_FRAGMENT | command::RUN_COMPUTE if fits => {
                let step = self.job(queue.pipe, command, fired);
                if step == Step::Done {
                    self.jobs[queue.pipe as usize] += 1;
                }
                step
            }
            command::RUN_BLITTER => Step::Refused(format!(
                "a RunBlitter at {command:#x}, which the driver never queues"
            )),
            _ => Step::Refused(format!(
                "a command of type {tag} at {command:#x} on a work queue of pipe {}",
                queue.pipe
            )),
        }
    }

    /// A barrier waits until the firmware stamp it names reaches its
    /// value.
    fn barrier(&mut self, command: u64) -> Step {
        use layout::barrier::*;
        let read = || -> Result<(u32, u32), Fault> {
            let stamp = self.vm.read_u64(command + WAIT_STAMP)?;
            let want = self.vm.read_u32(command + WAIT_VALUE)?;
            Ok((self.vm.read_u32(stamp)?, want))
        };
        match read() {
            Ok((now, want)) if stamp_reached(now, want) => Step::Done,
            Ok(_) => Step::Blocked,
            Err(f) => Step::Refused(format!("a barrier at {command:#x}: {f}")),
        }
    }

    /// A run command: its microsequence, operation by operation, with the
    /// handoff lock held and its context bound for the whole job (GP-a
    /// step 5).
    fn job(&mut self, pipe_type: u32, command: u64, fired: &mut [u32; 4]) -> Step {
        let (vm_slot, micro, micro_size, meta) = match pipe_type {
            pipe::VERTEX => (
                layout::vertex::VM_SLOT,
                layout::vertex::MICROSEQUENCE,
                layout::vertex::MICROSEQUENCE_SIZE,
                layout::vertex::META,
            ),
            pipe::FRAGMENT => (
                layout::fragment::VM_SLOT,
                layout::fragment::MICROSEQUENCE,
                layout::fragment::MICROSEQUENCE_SIZE,
                layout::fragment::META,
            ),
            _ => (
                layout::compute::VM_SLOT,
                layout::compute::MICROSEQUENCE,
                layout::compute::MICROSEQUENCE_SIZE,
                layout::compute::META,
            ),
        };
        let header = || -> Result<(u32, u64, u32), Fault> {
            Ok((
                self.vm.read_u32(command + vm_slot)?,
                self.vm.read_u64(command + micro)?,
                self.vm.read_u32(command + micro_size)?,
            ))
        };
        let (vm_slot, micro, size) = match header() {
            Ok(fields) => fields,
            Err(f) => return Step::Refused(format!("a job at {command:#x}: {f}")),
        };
        if size == 0 || size > MAX_MICROSEQ {
            return Step::Refused(format!(
                "a job at {command:#x} with a microsequence of {size} bytes"
            ));
        }
        let mut ops = vec![0u8; size as usize];
        if let Err(f) = self.vm.read(micro, &mut ops) {
            return Step::Refused(format!("the microsequence at {micro:#x}: {f}"));
        }
        let memory = self.vm.memory().clone();
        let handoff = Handoff::new(&memory, self.handoff);
        if !handoff.try_lock() {
            return Step::Blocked;
        }
        let bound = match self.users.bind(vm_slot) {
            Ok(()) => {
                handoff.set_current_slot(vm_slot);
                Ok(())
            }
            Err(f) => Err(f),
        };
        let result = match bound {
            Ok(()) => self.microsequence(pipe_type, command, meta, micro, &ops, fired),
            Err(f) => Err(format!(
                "the context {vm_slot} of a job at {command:#x}: {f}"
            )),
        };
        handoff.unlock();
        match result {
            Ok(()) => Step::Done,
            Err(why) => Step::Refused(why),
        }
    }

    fn microsequence(
        &mut self,
        pipe_type: u32,
        command: u64,
        meta: u64,
        micro: u64,
        ops: &[u8],
        fired: &mut [u32; 4],
    ) -> Result<(), String> {
        let mut pc = 0usize;
        while pc < ops.len() {
            let Some(word) = ops.get(pc..pc + 4) else {
                return Err(format!(
                    "the microsequence at {micro:#x} ends inside an operation"
                ));
            };
            let header = u32::from_le_bytes(word.try_into().unwrap());
            let code = header & 0xff;
            let Some(size) = op::size(code) else {
                return Err(format!(
                    "operation {code:#x} at {:#x}, which the driver does not emit",
                    micro + pc as u64
                ));
            };
            let at = micro + pc as u64;
            if pc + size as usize > ops.len() {
                return Err(format!(
                    "operation {code:#x} at {at:#x} runs past its microsequence"
                ));
            }
            match code {
                op::START_VERTEX | op::START_FRAGMENT | op::START_COMPUTE => {
                    self.start(pipe_type, command, code, at)?
                }
                op::FINALIZE_VERTEX => self.finalize(
                    at,
                    op::finalize_vertex::FW_STAMP,
                    op::finalize_vertex::STAMP_VALUE,
                )?,
                op::FINALIZE_FRAGMENT => self.finalize(
                    at,
                    op::finalize_fragment::FW_STAMP,
                    op::finalize_fragment::STAMP_VALUE,
                )?,
                op::FINALIZE_COMPUTE => self.finalize(
                    at,
                    op::finalize_compute::FW_STAMP,
                    op::finalize_compute::STAMP_VALUE,
                )?,
                // The renderer finished the job in its start operation.
                op::WAIT_FOR_IDLE | op::WAIT_FOR_IDLE2 => {}
                op::TIMESTAMP => self.timestamp(header, at)?,
                op::RETIRE_STAMP => self.retire(command + meta, fired)?,
                _ => unreachable!("op::size knows only these"),
            }
            pc += size as usize;
        }
        Ok(())
    }

    /// A start operation hands the job to the renderer.
    fn start(&mut self, pipe_type: u32, command: u64, code: u32, at: u64) -> Result<(), String> {
        let (want, params, slot, attachments) = match code {
            op::START_VERTEX => (
                pipe::VERTEX,
                op::start_vertex::JOB_PARAMS1,
                op::start_vertex::VM_SLOT,
                op::start_vertex::ATTACHMENTS,
            ),
            op::START_FRAGMENT => (
                pipe::FRAGMENT,
                op::start_fragment::JOB_PARAMS1,
                op::start_fragment::VM_SLOT,
                op::start_fragment::ATTACHMENTS,
            ),
            _ => (
                pipe::COMPUTE,
                op::start_compute::JOB_PARAMS1,
                op::start_compute::VM_SLOT,
                op::start_compute::ATTACHMENTS,
            ),
        };
        if want != pipe_type {
            return Err(format!(
                "start operation {code:#x} at {at:#x} in a job of pipe {pipe_type}"
            ));
        }
        let read = || -> Result<(u32, u64, u32), Fault> {
            Ok((
                self.vm.read_u32(at + slot)?,
                self.vm.read_u64(at + params)?,
                self.vm.read_u32(at + attachments + op::ATTACHMENTS_COUNT)?,
            ))
        };
        let (vm_slot, params, count) = read().map_err(fault("a start operation", at))?;
        if count > op::MAX_ATTACHMENTS {
            return Err(format!(
                "a start operation at {at:#x} with {count} attachments"
            ));
        }
        let mut list = Vec::with_capacity(count as usize);
        for n in 0..u64::from(count) {
            let entry = at + attachments + n * op::ATTACHMENT_SIZE;
            let address = self
                .vm
                .read_u64(entry)
                .map_err(fault("an attachment", entry))?;
            let size = self
                .vm
                .read_u32(entry + 8)
                .map_err(fault("an attachment", entry))?;
            list.push((address, size));
        }
        let stream = match code {
            op::START_VERTEX => {
                let va = params + layout::vertex::VDM_CTRL_STREAM_BASE;
                self.vm
                    .read_u64(va)
                    .map_err(fault("the vertex job's parameters", va))?
            }
            op::START_COMPUTE => {
                let va = params + layout::compute::CDM_CTRL_STREAM_BASE;
                self.vm
                    .read_u64(va)
                    .map_err(fault("the compute job's parameters", va))?
            }
            _ => 0,
        };
        let fragment = if code == op::START_FRAGMENT {
            Some(self.fragment(at, params)?)
        } else {
            None
        };
        let job = Job {
            pipe: pipe_type,
            command,
            vm_slot,
            stream,
            attachments: list,
            fragment,
        };
        if let Err(why) = self.users.bind(vm_slot) {
            return Err(format!(
                "the context {vm_slot} of a start operation at {at:#x}: {why}"
            ));
        }
        // GZ4 turns a renderer's refusal into the fault conversation; here
        // it is a line, and the job completes.
        if let Err(why) = self.renderer.run(&job, self.users) {
            self.note(format!("the renderer: {why}"));
        }
        Ok(())
    }

    /// The render pass of a fragment job, from its two parameter blocks,
    /// which the start operation names.
    fn fragment(&self, at: u64, params1: u64) -> Result<Fragment, String> {
        use layout::fragment::*;
        let params2 = self
            .vm
            .read_u64(at + op::start_fragment::JOB_PARAMS2)
            .map_err(fault("a start operation", at))?;
        let read = || -> Result<Fragment, Fault> {
            Ok(Fragment {
                width: self.vm.read_u32(params1 + WIDTH)?,
                height: self.vm.read_u32(params1 + HEIGHT)?,
                usc_base: self.vm.read_u64(params1 + USC_EXEC_BASE)?,
                eot_usc: self.vm.read_u32(params2 + EOT_USC)?,
            })
        };
        read().map_err(fault("the fragment job's parameters", params1))
    }

    /// A finalize operation writes the firmware stamp of the job.
    fn finalize(&mut self, at: u64, stamp: u64, value: u64) -> Result<(), String> {
        let stamp = self
            .vm
            .read_u64(at + stamp)
            .map_err(fault("a finalize operation", at))?;
        let value = self
            .vm
            .read_u32(at + value)
            .map_err(fault("a finalize operation", at))?;
        self.vm
            .write_u32(stamp, value)
            .map_err(fault("a firmware stamp", stamp))
    }

    /// A timestamp operation writes host time where the job's timestamp
    /// pointers say: the kernel's, through the field it names, and the
    /// user's of the start or the end.
    fn timestamp(&mut self, header: u32, at: u64) -> Result<(), String> {
        use op::timestamp::*;
        let now = (self.clock)();
        let start = header & START != 0;
        let read = |offset| {
            self.vm
                .read_u64(at + offset)
                .map_err(fault("a timestamp operation", at))
        };
        let update = read(UPDATE_TS)?;
        let user = read(USER_TS_POINTERS)?;
        let command_time = read(COMMAND_TIME)?;
        let kernel = self
            .vm
            .read_u64(update)
            .map_err(fault("the timestamp pointers", update))?;
        let user = self
            .vm
            .read_u64(user + if start { 0 } else { 8 })
            .map_err(fault("the user timestamp pointers", user))?;
        if start {
            self.vm
                .write_u64(command_time, now)
                .map_err(fault("the command time", command_time))?;
        }
        for target in [kernel, user] {
            if target != 0 {
                self.vm
                    .write_u64(target, now)
                    .map_err(fault("a timestamp", target))?;
            }
        }
        Ok(())
    }

    /// The last operation of a job: the driver's stamp of the job's slot
    /// gets its value, and the slot fires.
    fn retire(&mut self, meta: u64, fired: &mut [u32; 4]) -> Result<(), String> {
        use layout::meta::*;
        let read = || -> Result<(u64, u32, u32), Fault> {
            Ok((
                self.vm.read_u64(meta + STAMP)?,
                self.vm.read_u32(meta + STAMP_VALUE)?,
                self.vm.read_u32(meta + STAMP_SLOT)?,
            ))
        };
        let (stamp, value, slot) = read().map_err(fault("a job's meta", meta))?;
        if slot >= STAMP_SLOTS {
            return Err(format!("a job's meta at {meta:#x} names stamp slot {slot}"));
        }
        self.vm
            .write_u32(stamp, value)
            .map_err(fault("a stamp", stamp))?;
        fired[slot as usize / 32] |= 1 << (slot % 32);
        Ok(())
    }

    /// The `Flag` event of the fired slots, when the event channel has
    /// room: `true` when it was written, and the driver is to be told.
    pub fn send_events(&mut self, ring: &Ring, state: &mut QueueState) -> bool {
        if state.fired == [0; 4] {
            return false;
        }
        // The driver moves the read pointer, the firmware the write
        // pointer.
        let Some((rptr, wptr)) = self.pointers("the event channel", ring, 0x20) else {
            return false;
        };
        let next = (wptr + 1) % ring.count;
        if next == rptr {
            // Full: the bits wait for the driver to read.
            return false;
        }
        let mut msg = [0u8; super::initdata::event::SIZE as usize];
        msg[..4].copy_from_slice(&event_msg::FLAG.to_le_bytes());
        for (n, word) in state.fired.iter().enumerate() {
            let at = event_msg::FIRING as usize + 4 * n;
            msg[at..at + 4].copy_from_slice(&word.to_le_bytes());
        }
        let at = ring.ring + u64::from(wptr) * super::initdata::event::SIZE;
        let written = self
            .vm
            .write(at, &msg)
            .and_then(|()| self.vm.write_u32(ring.state + 0x20, next));
        match written {
            Ok(()) => {
                state.fired = [0; 4];
                true
            }
            Err(f) => {
                self.note(format!("the event channel does not map: {f}"));
                false
            }
        }
    }

    /// The firmware control channel: each message is a flush request of a
    /// handoff slot, done by dropping the cached translations of its range
    /// and saying so in the slot's state.
    pub fn fwctl(&mut self, ring: &Ring) {
        let Some((mut rptr, wptr)) = self.pointers("the firmware control channel", ring, 0x10)
        else {
            return;
        };
        while rptr != wptr {
            let at = ring.ring + u64::from(rptr) * fwctl::SIZE;
            match self.vm.read_u32(at + fwctl::SLOT) {
                Ok(slot) if u64::from(slot) < handoff::FLUSH_SLOTS => self.flush(slot),
                Ok(slot) => self.note(format!("a flush request of slot {slot}")),
                Err(f) => self.note(format!("a firmware control message does not map: {f}")),
            }
            rptr = (rptr + 1) % ring.count;
        }
        if let Err(f) = self.vm.write_u32(ring.state, rptr) {
            self.note(format!(
                "the firmware control channel's state does not map: {f}"
            ));
        }
    }

    fn flush(&mut self, slot: u32) {
        let memory = self.vm.memory().clone();
        let handoff = Handoff::new(&memory, self.handoff);
        let (state, start, size) = handoff.flush_request(slot);
        if state != handoff::FLUSH_REQUESTED {
            self.note(format!("a flush request of slot {slot} in state {state}"));
            return;
        }
        // Slot 64 is the kernel's half, which the model does not cache.
        if (slot as usize) < super::uat::CONTEXTS {
            self.users.flush(slot, start, size);
        }
        handoff.flush_done(slot);
    }
}
