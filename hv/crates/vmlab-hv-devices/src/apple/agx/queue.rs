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
//! What differs from release to release is in the table of the jobs
//! (`jobs.rs`): the places in a message, a command and an operation. The
//! text and the names here are those of 13.5.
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
//! driver does not emit is refused by name (GD8): one line says why, and
//! a run command whose stamps the model can read ends in the error
//! conversation of card GZ4 below; any other is taken with no effect.
//!
//! The error conversation (card GZ4, GP-a step 7). Sources, read for facts
//! under D3: `fw/channels.rs` (`EventMsg`, `ChannelErrorType`,
//! `DeviceControlMsg::RecoverChannel` and `DestroyContext`), `channel.rs`
//! (how the driver dispatches the events), `gpu.rs` (`handle_fault`,
//! `handle_timeout`, `handle_channel_error`, `mark_pending_events`,
//! `recover`), `regs.rs` (`get_fault_info`), `workqueue.rs` (a failed
//! command completes only when its stamp is reached) and
//! `fw/initdata.rs` (`FwStatusFlags`, `PendingStamp`):
//!
//! - A job whose address does not map in its context **faults**: the
//!   fault information register of `sgx` says where ([`fault_info`]), the
//!   job's stamp goes into the globals' pending stamps, the firmware halts
//!   (`halt_count` and `halted` of `FwStatus`) and sends `Fault`. A job
//!   that the renderer stops at [`JOB_DEADLINE_NS`] of host time
//!   ([`RenderError::Late`], GD32 of GS1) halts the same way with
//!   `Timeout` and no fault information. The driver marks the
//!   pending stamps failed and asks the firmware to resume by `resume`,
//!   with no doorbell, so the firmware looks at it each time it is polled
//!   ([`Engine::resume`]). Then the faulted job retires: its stamps get
//!   their values and its slot fires, which completes it with the error
//!   the driver gave it. Its queue moves on, and so do the others.
//! - The driver **asks for a halt** while a job runs too long for it, 5 s after
//!   its start (cards #3220 and #3673). Each request has a number, and the
//!   driver waits for the count of the halts that is one more. The firmware
//!   stops the job ([`Stop`]), which gives `ChannelError` as a refused one,
//!   counts, and runs on. The driver's `RecoverChannel` takes the job off its
//!   queue. Mark TR: no source says what Apple's firmware answers. Apple's
//!   driver of 13.5 has the number 0 each time, panics when the count goes past
//!   1, and at a `Timeout` (stop G1410).
//! - A job that the model **refuses** gives `ChannelError` (`Aborted`)
//!   with its slot and value. Its queue waits until the driver's
//!   `RecoverChannel` names it ([`Engine::recover_channel`]): then the job
//!   retires with the value the driver gives, and the queue moves on.
//! - **27.3.1** (card #3581, stop G2273, mark TR) has the same conversation
//!   for a refused and for a slow compute job. Its request for a halt is one
//!   number later, it finds the halt in other words of the firmware status
//!   ([`super::initdata::HaltWords`]), and it answers a `ChannelError` of its
//!   own number with a `RecoverChannel` of its own. The other queues run on
//!   after a `ChannelError`. A request whose job is over by then halts
//!   nothing. Any other halt has two stages ([`super::initdata::stage`]),
//!   which a kick does not end: no job starts before the driver ends it.
//!   How its firmware tells a `Fault` or a `Timeout` is not known, so both give
//!   `ChannelError`.
//! - `DestroyContext` drops the translations, and the queues, the vertex
//!   streams and the passed barriers of the context it names
//!   ([`Engine::destroy_context`]).
//! - A job's stamps and timestamps are written when its whole
//!   microsequence succeeded, and not before (reviewer note N3 of #1711).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use super::initdata::{JobHalt, Ring, Table, globals, stage};
use super::jobs::{Command, Does, Op};
use super::thread::{Hardware, Landed, RenderThread};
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

/// The pipe of a job that gives the hardware nothing ([`super::jobs::Jobs::signal`]).
const NO_PIPE: u32 = u32::MAX;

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
    /// The queue's `GpuContextData`, which `DestroyContext` names.
    pub const GPU_CONTEXT: u64 = 0xa4;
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
        /// `TilingParameters::unk_28` (GZ26b2b), `TA_RENDER_TARGET_MAX`,
        /// from `JobParameters1`: the tiling parameters follow it, 0x384
        /// bytes on G13, and `tpc` follows them at `JOB_PARAMS1 + 0x424`.
        pub const TA_RENDER_TARGET_MAX: u64 = 0x3ac;
        /// `EncoderParams::sampler_array` and `sampler_count` (GZ23): the
        /// sampler heap of the command, 0x28 bytes of `EncoderParams`
        /// before the five words in front of `meta`.
        pub const SAMPLER_ARRAY: u64 = 0x548;
        pub const SAMPLER_COUNT: u64 = 0x550;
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
        /// Within `JobParameters1` (G86): `utile_config`, its first word:
        /// the samples, then the tile's width and height in 16 pixels at
        /// bits 12 and 14 (`queue/render.rs` of the kernel driver).
        pub const UTILE_CONFIG: u64 = 0x00;
        /// Within `JobParameters1` (GZ6): the background program's USC
        /// words (`bg.address`, after `utile_config`, `unk_4` and
        /// `bg.rsrc_spec`), relative to `usc_exec_base_isp`.
        pub const BG_USC: u64 = 0x10;
        /// Within `JobParameters2`: `eot_usc`, the end-of-tile program's
        /// USC words, relative to `usc_exec_base_isp`.
        pub const EOT_USC: u64 = 0x04;
        /// Within `JobParameters1` (GZ9): the scissor and depth bias arrays
        /// (`isp_scissor_base`, `isp_dbias_base`, after
        /// `ppp_multisamplectl` at 0x18), the depth/stencil load/store
        /// control (`zls_ctrl`, after `aux_fb_info`, `isp_zls_pixels` and
        /// `isp_oclqry_base`), and the depth and stencil buffers' load and
        /// store addresses and their layer strides.
        pub const SCISSOR_BASE: u64 = 0x20;
        /// Within `JobParameters1` (GZ26b): `ppp_multisamplectl`, the
        /// sample locations of the render pass (`hk_queue.c`,
        /// `agx_pipe.c`).
        pub const PPP_MULTISAMPLECTL: u64 = 0x18;
        pub const DBIAS_BASE: u64 = 0x28;
        /// Within `JobParameters1` (GZ25e): `aux_fb_info.isp_ctl`, after
        /// the depth bias array. The kernel writes `0xc000` and the
        /// render command's `DRM_ASAHI_RENDER_DBIAS_IS_INT`, the hardware
        /// bit itself (bit 18, `queue/render.rs`).
        pub const ISP_CTL: u64 = 0x30;
        /// Within `JobParameters1` (GZ25): `isp_oclqry_base`, the buffer of
        /// 64-bit occlusion results the render pass counts into, after
        /// `aux_fb_info` and `isp_zls_pixels`.
        pub const OCLQRY_BASE: u64 = 0x50;
        pub const ZLS_CTRL: u64 = 0x58;
        pub const Z_LOAD: u64 = 0x60;
        pub const Z_STORE: u64 = 0x68;
        pub const S_LOAD: u64 = 0x70;
        pub const S_STORE: u64 = 0x78;
        pub const Z_LOAD_STRIDE: u64 = 0x80;
        pub const S_LOAD_STRIDE: u64 = 0x90;
        /// The metadata of a compressed depth or stencil buffer (GZ9c):
        /// `z_load_comp`, `z_store_comp`, `s_load_comp` and `s_store_comp`,
        /// each followed by its stride, after the four strides at 0x80.
        pub const Z_LOAD_COMP: u64 = 0xa0;
        pub const Z_STORE_COMP: u64 = 0xb0;
        pub const S_LOAD_COMP: u64 = 0xc0;
        pub const S_STORE_COMP: u64 = 0xd0;
        /// GZ32q: the strides of the metadata's layers, after the load's
        /// metadata (the kernel writes the render command's one
        /// `comp_stride` into the load's and the store's).
        pub const Z_LOAD_COMP_STRIDE: u64 = 0xa8;
        pub const S_LOAD_COMP_STRIDE: u64 = 0xc8;
        /// Within `JobParameters2`: the background object's depth and its
        /// values (`isp_bgobjdepth`, `isp_bgobjvals`): the clear depth and,
        /// in the low byte, the clear stencil.
        pub const BG_DEPTH: u64 = 0x30;
        pub const BG_VALS: u64 = 0x34;
        /// `EncoderParams::sampler_array` and `sampler_count` (GZ23), the
        /// sampler heap of the render pass: `EncoderParams` ends at the
        /// five words in front of `meta` (`process_empty_tiles` to
        /// `unk_v13_3`).
        pub const SAMPLER_ARRAY: u64 = 0x8ac;
        pub const SAMPLER_COUNT: u64 = 0x8b4;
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
        /// `usc_exec_base_cp` within `JobParameters1`, after five pointers
        /// and the stream base (GZ14): the base of the launches' USC
        /// addresses.
        pub const USC_EXEC_BASE: u64 = 0x30;
        /// `EncoderParams::sampler_array` and `sampler_count` (GZ23):
        /// `EncoderParams` is right in front of `meta`.
        pub const SAMPLER_ARRAY: u64 = 0x274;
        pub const SAMPLER_COUNT: u64 = 0x27c;
    }
    /// `RunBlitter` (G2561, card #3640): a pass with no vertex stream that runs
    /// a kernel for each of its tiles, which 13.5 queues for the smaller levels
    /// of a texture. m1n1 names the layout (`cmdqueue.py`: `WorkCommandBlit`,
    /// `BlitInfo`, `pipeline_base`) and leaves the most fields without a
    /// meaning. From [`blitter::PARAMS`] to `ISP_CTL` they are those of a
    /// fragment job's `JobParameters1`. Mark TR for that and for the fields that
    /// m1n1 leaves open: from the commands for the levels of three textures of
    /// our own test program.
    pub mod blitter {
        pub const VM_SLOT: u64 = 0x0c;
        /// The words of `JobParameters1`: `UTILE_CONFIG`, `BG_USC`,
        /// `PPP_MULTISAMPLECTL` and `ISP_CTL` of [`super::fragment`].
        pub const PARAMS: u64 = 0x18;
        /// The list that names the kernel ([`super::super::cdm::tile_launch`]), a
        /// VA of the context.
        pub const TILE_LIST: u64 = 0xf0;
        /// `pipeline_base`.
        pub const USC_EXEC_BASE: u64 = 0x108;
        pub const EOT_USC: u64 = 0x364;
        /// The square root of 3 over the width, and then over the height, of the
        /// largest level that the pass stores, as 32-bit floats.
        pub const SIDES: u64 = 0x370;
        /// The size of that level in tiles, 16 bits for each side.
        pub const TILES: u64 = 0x380;
        pub const MICROSEQUENCE: u64 = 0x498;
        pub const MICROSEQUENCE_SIZE: u64 = 0x4a0;
        /// The driver writes a size that ends inside the finalize operation. This
        /// many bytes more hold that operation, of m1n1's size, and the end.
        pub const MICROSEQUENCE_REST: u32 = 0x60;
        pub const META: u64 = 0x5b8;
        pub const SIZE: u64 = 0x680;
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
    /// `StartBlitCmd` and `FinalizeBlitCmd` of m1n1 (G2561).
    pub const START_BLIT: u32 = 0x26;
    pub const FINALIZE_BLIT: u32 = 0x27;
    pub const START_COMPUTE: u32 = 0x29;
    pub const FINALIZE_COMPUTE: u32 = 0x2a;

    /// The size of operation `code`, or `None` for one the driver does
    /// not emit.
    pub fn size(code: u32) -> Option<u64> {
        super::super::jobs::JOBS_13_5.op(code).map(|op| op.size)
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
    pub mod start_blit {
        pub const VM_SLOT: u64 = 0x28;
    }
    pub mod finalize_blit {
        pub const FW_STAMP: u64 = 0x28;
        pub const STAMP_VALUE: u64 = 0x30;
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
    pub const FAULT: u32 = 0;
    pub const FLAG: u32 = 1;
    pub const TIMEOUT: u32 = 4;
    /// At 13.5: the interface table has the type ([`Table::channel_error`]).
    pub const CHANNEL_ERROR: u32 = 8;
    /// `Flag`: four words of fired slots.
    pub const FIRING: u64 = 0x04;
    /// `Timeout`: the count, a word the driver only prints, the slot.
    pub const TIMEOUT_COUNTER: u64 = 0x04;
    pub const TIMEOUT_SLOT: u64 = 0x0c;
    /// `ChannelError`: the type, the pipe, the slot and the value.
    pub const ERROR_TYPE: u64 = 0x04;
    pub const ERROR_PIPE: u64 = 0x08;
    pub const ERROR_SLOT: u64 = 0x0c;
    pub const ERROR_VALUE: u64 = 0x10;
    /// `ChannelErrorType::Aborted`: what a refused job gives.
    pub const ABORTED: u32 = 2;
}

/// The deadline of a job in host time (GD32 of GS1, GQ17 answered O2 by
/// the operator): from the start of [`Renderer::run`], checked before each
/// submission of the job after its first (the next part of a render, the
/// next submission of a launch). Past it the renderer runs no further
/// submission and returns [`RenderError::Late`], which the firmware
/// answers with `Timeout`. A job that returns `Ok` is answered `Ok`
/// whatever it took, so `Timeout` is never the answer to a job whose bytes
/// are in guest RAM; the deadline is exact to one submission.
pub const JOB_DEADLINE_NS: u64 = 10_000_000_000;

/// The fault information register of `sgx` (`regs.rs`'s decoding): bit 0
/// says a fault is held, the reason in bits 3:1 (0: not mapped), a read
/// in bit 4, the level in bits 8:7, the unit in bits 16:9, the context in
/// bits 22:17 and the address in units of 64 bytes from bit 30.
pub fn fault_info(va: u64, write: bool, level: u8, unit: u8, vm_slot: u32) -> u64 {
    1 | u64::from(!write) << 4
        | u64::from(level & 3) << 7
        | u64::from(unit) << 9
        | u64::from(vm_slot & 0x3f) << 17
        | (va >> 6) << 30
}

/// The unit a fault of each pipe names, values of ours inside the
/// driver's table: the VDM's control stream reader, the ZLS, and the
/// CDM's.
pub const FAULT_UNITS: [u8; 3] = [0xa7, 0x0e, 0xa2];

/// Whether a message waits in any pipe channel (card #2867): its read
/// pointer is not its write pointer. A channel whose state does not map
/// waits for nothing here: [`Engine::take_pipe_messages`] says so.
pub fn pipe_message_waits(vm: &KernelVm, pipes: &[[Ring; 3]]) -> bool {
    pipes.iter().flatten().any(|ring| {
        matches!(
            (vm.read_u32(ring.state), vm.read_u32(ring.state + 0x20)),
            (Ok(r), Ok(w)) if r != w
        )
    })
}

/// What a job owes the driver when it ends, read before it runs: its
/// stamp, value and slot (`JobMeta`), and the firmware stamp of its
/// finalize operation with its value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Retire {
    pub stamp: u64,
    pub value: u32,
    pub slot: u32,
    #[serde(default)]
    pub fw_stamp: Option<(u64, u32)>,
}

/// Why the firmware halted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum HaltCause {
    Fault,
    Timeout,
}

/// The firmware halted on a job, and waits for the driver's `resume`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Halt {
    pub cause: HaltCause,
    pub retire: Retire,
    /// The entry of the globals' pending stamps the firmware filled.
    pub pending: Option<u32>,
}

/// A queue whose job gave `ChannelError`: it waits for `RecoverChannel`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Errored {
    pub queue: u64,
    pub pipe: u32,
    pub retire: Retire,
}

/// An event that waits for room in the event channel, after the `Flag`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Event {
    Fault,
    Timeout { counter: u32, slot: u32 },
    ChannelError { pipe: u32, slot: u32, value: u32 },
}

/// The events that wait at most: one halt and one error for each queue.
pub const MAX_EVENTS: usize = MAX_QUEUES + 1;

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
    /// The halt the firmware waits in (card GZ4).
    #[serde(default)]
    pub halt: Option<Halt>,
    /// The queues that wait for `RecoverChannel`.
    #[serde(default)]
    pub errored: Vec<Errored>,
    /// The events that wait for room in the event channel.
    #[serde(default)]
    pub events: Vec<Event>,
    /// The `Timeout` events sent, which the next one counts.
    #[serde(default)]
    pub timeouts: u32,
    /// The firmware of 27.3.1 stopped because the driver asked it to (card
    /// #2860), and waits for the driver's word. No job is halted.
    #[serde(default)]
    pub requested_halt: bool,
    /// The streams of the vertex jobs whose fragment jobs have not run, the
    /// oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub streams: Vec<Stream>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub passed: Vec<Passed>,
    /// The streams of the fragment jobs that wait for a pipeline.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub put_back: Vec<PutBack>,
    /// The queues whose first job waits for a pipeline of the host, with what
    /// says that it is there. After a restore the job looks again.
    #[serde(skip)]
    pub builds: Vec<(u64, Built)>,
    /// A job that would wait for a pipeline fails as late: the driver asked
    /// for a halt and waits no longer (G2675).
    #[serde(skip)]
    pub no_waits: bool,
    /// The driver waits for the answer to its request for a halt.
    #[serde(skip)]
    pub open_halt: Option<OpenHalt>,
}

/// Which jobs may start before the answer to the driver's request for a halt
/// (stop G3520, card #3863).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenHalt {
    /// The queues of the jobs that the answer waits for.
    pub awaited: Vec<u64>,
    /// Another render may start too. Another compute job may not.
    pub renders: bool,
}

impl QueueState {
    /// The stream of a fragment job of context `vm_slot` on `queue`: that of
    /// the vertex job whose stamp the last barrier before the job waited for.
    /// Renders of several queues of one context can be in the queues at once
    /// (card #3182), so the oldest stream of the context is its only when no
    /// barrier names one.
    pub fn stream_of(&mut self, queue: u64, vm_slot: u32) -> Option<Stream> {
        let of_context = |s: &Stream| s.vm_slot == vm_slot;
        let named = |p: &Passed| {
            let stamp = (p.stamp, p.value);
            let is = |s: &Stream| of_context(s) && s.stamps.contains(&stamp);
            self.streams.iter().position(is)
        };
        let passed = self.passed.iter().rev().filter(|p| p.queue == queue);
        let at = passed.filter_map(named).next();
        let at = at.or_else(|| self.streams.iter().position(of_context))?;
        Some(self.streams.remove(at))
    }

    /// The stream of the fragment job of `command` on `queue`: the one that it
    /// took when it started the first time, else as [`Self::stream_of`].
    fn stream_for(&mut self, queue: u64, command: u64, vm_slot: u32) -> Option<Stream> {
        if let Some(at) = self.put_back.iter().position(|p| p.queue == queue) {
            let back = self.put_back.remove(at);
            if back.command == command {
                return Some(back.stream);
            }
        }
        self.stream_of(queue, vm_slot)
    }

    /// Whether the jobs of `queue` start only after the answer to the driver's
    /// request for a halt.
    pub fn waits_for_halt(&self, queue: &Queue) -> bool {
        self.open_halt.as_ref().is_some_and(|halt| {
            let other = !halt.awaited.contains(&queue.info);
            other && (queue.pipe == pipe::COMPUTE || !halt.renders)
        })
    }

    /// Whether a job waits for a pipeline of the host.
    pub fn builds(&self) -> bool {
        !self.builds.is_empty()
    }

    /// Nothing waits: no queue, no slot, no halt, no event.
    pub fn idle(&self) -> bool {
        self.queues.is_empty()
            && self.fired == [0; 4]
            && self.halt.is_none()
            && !self.requested_halt
            && self.errored.is_empty()
            && self.events.is_empty()
    }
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
    /// job, as a VA of the context. That of a fragment job is its vertex
    /// job's, 0 without one ([`QueueState::stream_of`]).
    pub stream: u64,
    /// The base of a compute job's USC addresses (`usc_exec_base_cp`), a
    /// VA of the context; 0 for the other jobs (GZ14).
    pub usc_base: u64,
    /// The attachments of the start operation: a VA of the context and a
    /// size each.
    pub attachments: Vec<(u64, u32)>,
    /// What a fragment job's parameters say of its render pass (GZ5). A compute
    /// job that has it is a kernel over the tiles of that pass (G2561), and its
    /// stream is the list that names the kernel.
    pub fragment: Option<Fragment>,
    /// The sampler heap of the command (GF36, GD19, GZ23): a VA of the
    /// context and the count of 8-byte samplers; 0 and 0 when the stream
    /// uses none.
    pub sampler_heap: u64,
    pub sampler_count: u32,
    /// The layers of a vertex job's render (GZ26b2b), from its tiling
    /// parameters ([`layers_of`]), and of the fragment job that has its
    /// stream; 1 for the other jobs.
    pub layers: u32,
}

/// The layers of a render from `TA_RENDER_TARGET_MAX`, the tiling
/// parameter the kernel writes `0xe000 | (layers - 1)` into for a layered
/// render and `0x8000` for one of one layer (`queue/render.rs` of the
/// Asahi kernel, `unk_28`).
pub fn layers_of(ta_render_target_max: u32) -> u32 {
    if ta_render_target_max & 0x2000 != 0 {
        (ta_render_target_max & 0x7ff) + 1
    } else {
        1
    }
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
    /// The background program's USC words, relative to `usc_base`, with
    /// Mesa's flag bits (GZ6).
    pub bg_usc: u32,
    /// The depth and stencil of the render pass (GZ9).
    pub zs: ZsWords,
    /// The sampler heap of the render command (GZ23), as [`Job`] has it.
    pub sampler_heap: u64,
    pub sampler_count: u32,
    /// `ppp_multisamplectl`: the sample locations, a nibble of x and one
    /// of y for each sample (GZ26b, GX18).
    pub multisamplectl: u64,
    /// `isp_oclqry_base`: the occlusion results of the render pass, a VA
    /// of the context (GD21, GZ25).
    pub oclqry_base: u64,
    /// G86: the width and height of a tile in pixels ([`tile_size`]).
    pub tile_size: Option<(u32, u32)>,
    /// G445: the samples of a pixel of the render pass ([`pass_samples`]).
    pub samples: u32,
}

/// The width and height of a tile in pixels, by `utile_config` (G86):
/// `None` for a size the kernel driver does not write.
pub fn tile_size(utile_config: u32) -> Option<(u32, u32)> {
    let side = |at: u32| match (utile_config >> at) & 3 {
        n @ (1 | 2) => Some(16 * n),
        _ => None,
    };
    Some((side(12)?, side(14)?))
}

/// The width and height of the pass of a `RunBlitter` (G2561), from
/// [`layout::blitter::SIDES`], when they agree with its tiles.
pub fn blit_size(
    sides: [f32; 2],
    tiles: u32,
    tile: Option<(u32, u32)>,
) -> Result<[u32; 2], String> {
    let size = sides.map(|s| (3f64.sqrt() / f64::from(s)).round());
    let fits = |n: usize, side: u32, tiles: u32| {
        (1.0..=16384.0).contains(&size[n]) && (size[n] as u32).div_ceil(side) == tiles
    };
    match tile {
        Some((w, h)) if fits(0, w, tiles & 0xffff) && fits(1, h, tiles >> 16) => {
            Ok(size.map(|s| s as u32))
        }
        _ => Err(format!(
            "a RunBlitter of {:.2}x{:.2} pixels in {}x{} tiles of {tile:?}",
            size[0],
            size[1],
            tiles & 0xffff,
            tiles >> 16
        )),
    }
}

/// The samples of a pixel of the render pass, by `utile_config` (G445, card
/// #3028): the kernel driver writes their log2 into its low bits
/// (`queue/render.rs`). 1 for a value it does not write.
pub fn pass_samples(utile_config: u32) -> u32 {
    match utile_config & 0xfff {
        n @ (1 | 2) => 1 << n,
        _ => 1,
    }
}

/// The words of a fragment job's parameters for its depth and stencil
/// (GZ9), as the kernel copied them from the user's command; what they mean
/// is [`super::zs::Buffers`] and [`super::zs::read_scissor`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ZsWords {
    /// The scissor array: a VA of the context.
    pub scissor_base: u64,
    /// The depth bias array: a VA of the context.
    pub dbias_base: u64,
    /// `isp_ctl` (GZ25e): its bit 18 says how the hardware reads the
    /// depth bias array ([`super::zs::DBIAS_IS_INT`]).
    pub isp_ctl: u32,
    /// The `ZLS Control` word.
    pub zls_ctrl: u64,
    pub z_load: u64,
    pub z_store: u64,
    pub s_load: u64,
    pub s_store: u64,
    pub z_stride: u64,
    pub s_stride: u64,
    /// The metadata of a compressed buffer's load and store (GZ9c).
    pub z_load_comp: u64,
    pub z_store_comp: u64,
    pub s_load_comp: u64,
    pub s_store_comp: u64,
    /// The strides of the layers of the metadata (GZ32q).
    pub z_comp_stride: u64,
    pub s_comp_stride: u64,
    pub bg_depth: u32,
    pub bg_vals: u32,
}

/// Why a renderer did not run a job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RenderError {
    /// An address of the job does not map in its context: a GPU fault.
    Fault { va: u64, write: bool, fault: Fault },
    /// The renderer refuses the job (GD8), and says why.
    Refused(String),
    /// The host lost the device under the job (B4 of GZ8-REPORT.md): its
    /// driver ended work of ours that ran past its own limit, which on
    /// amdgpu is the 2 s `lockup_timeout`. The firmware's answer to a job
    /// that runs too long is `Timeout`, so that is what the guest gets.
    Lost(String),
    /// The job passed [`JOB_DEADLINE_NS`] of host time and the renderer
    /// ran no further submission of it (GD32): the firmware's answer to a
    /// job that runs too long is `Timeout`, as for [`RenderError::Lost`].
    /// No write-back has run; a render or a launch that stores has stored
    /// in the submissions before (GR28).
    Late(String),
    /// The firmware halts, and the renderer ran no further submission of the
    /// job ([`Stop`], card #3220). As for [`RenderError::Late`], what ran
    /// before may have stored.
    Stopped(String),
    /// The host builds a pipeline that the job needs, for seconds, beside the
    /// jobs (G2670, card #3645). Nothing of the job has reached guest memory:
    /// it starts again when the pipeline is there. Only
    /// [`Renderer::run_beside`] gives it.
    Builds(Built),
}

/// Whether a pipeline that a job waits for is built, or refused by the host
/// ([`RenderError::Builds`]).
#[derive(Clone, Debug, Default)]
pub struct Built(Arc<AtomicBool>);

impl Built {
    pub fn is_over(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    pub fn over(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// One is equal to itself alone.
impl PartialEq for Built {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Built {}

impl std::fmt::Display for RenderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RenderError::Fault { va, write, fault } => write!(
                f,
                "a {} of {va:#x}: {fault}",
                if *write { "write" } else { "read" }
            ),
            RenderError::Refused(why) => f.write_str(why),
            RenderError::Lost(why) => write!(f, "the host lost the device: {why}"),
            RenderError::Late(why) | RenderError::Stopped(why) => f.write_str(why),
            RenderError::Builds(_) => f.write_str("the host builds a pipeline for the job"),
        }
    }
}

/// The firmware's word to the job that runs that it is to end (card #3220):
/// the renderer looks at it before each submission.
pub type Stop = Arc<AtomicBool>;

/// The renderer behind the start operations. A job is done when the call
/// returns: the model runs one job at a time, in the order of the queues,
/// on the thread that called the firmware or on one of its own
/// (`thread.rs`).
pub trait Renderer: Send {
    fn run(&mut self, job: &Job, users: &mut UserVm) -> Result<(), RenderError>;
    /// [`Self::run`] for a caller that starts the job again after
    /// [`RenderError::Builds`].
    fn run_beside(&mut self, job: &Job, users: &mut UserVm) -> Result<(), RenderError> {
        self.run(job, users)
    }
    /// The guest's driver initialized the firmware, so jobs will come: start
    /// what takes long now, and not in the call of the first job (card
    /// #2980). It returns at once.
    fn prepare(&mut self) {}
    /// The flag by which the firmware stops the job that runs, given once,
    /// before the first job. A renderer whose jobs are short needs none.
    fn stop_by(&mut self, _stop: Stop) {}
    /// The GPU lost its state (the power domain went off, a reset, a
    /// restored snapshot): drop every cache (GD7).
    fn reset(&mut self) {}
}

/// What a vertex job left for its fragment job (GD3).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Stream {
    pub vm_slot: u32,
    pub address: u64,
    pub layers: u32,
    /// The stamps that the vertex job wrote at its end: a kernel VA and a
    /// value each.
    pub stamps: Vec<(u64, u32)>,
    /// The `GpuContextData` of the job's queue, read when the job started: at
    /// `DestroyContext` the guest may have freed the queue. `None` where it
    /// did not map, and in a snapshot from before card #3456: such a stream
    /// stays until a fragment job takes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<u64>,
}

/// The stream of a fragment job that waits for a pipeline of the host: the
/// job takes it again when it starts again (G2670, card #3645).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PutBack {
    pub queue: u64,
    pub command: u64,
    pub stream: Stream,
}

/// A barrier that a queue went past, for the queue's next job: the stamp that
/// it waited for and the value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Passed {
    pub queue: u64,
    pub stamp: u64,
    pub value: u32,
    /// As [`Stream::context`], read when the queue went past the barrier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<u64>,
}

/// The most vertex streams that wait for their fragment jobs, and the most
/// barriers past which a queue has no job yet (GR8): past it the oldest is
/// dropped. A fragment job without its stream draws only its background.
pub const MAX_STREAMS: usize = 4096;
pub const MAX_PASSED: usize = 4096;

/// The renderer of GZ3: it draws nothing. It checks that every address of
/// the job maps in the job's context, as a renderer that reads them would
/// need, and keeps the jobs it saw for a test. An address that does not
/// map is a fault (card GZ4).
#[derive(Default)]
pub struct NullRenderer {
    pub jobs: Vec<Job>,
}

/// How many jobs [`NullRenderer`] keeps.
const KEPT_JOBS: usize = 64;

impl Renderer for NullRenderer {
    fn run(&mut self, job: &Job, users: &mut UserVm) -> Result<(), RenderError> {
        if self.jobs.len() == KEPT_JOBS {
            self.jobs.remove(0);
        }
        self.jobs.push(job.clone());
        check_mapped(job, users)
    }
}

/// GZ4: an address the job reads that does not map in its context is a
/// GPU fault before anything runs. That is its control stream. Its
/// attachments are not read (card #2867, GPU YC5, stop G12): they name
/// the buffers whose compression errors the firmware checks
/// (`has_attachments` in Asahi's `fw/microseq.rs`), and Apple's driver of
/// 13.5 gives a fragment job an attachment at an address that maps in no
/// context, which the model took for a fault and halted on.
pub fn check_mapped(job: &Job, users: &mut UserVm) -> Result<(), RenderError> {
    // A fragment job's stream was its vertex job's to check.
    if job.stream == 0 || job.pipe == pipe::FRAGMENT {
        return Ok(());
    }
    users
        .translate(job.vm_slot, job.stream)
        .map(|_| ())
        .map_err(|fault| RenderError::Fault {
            va: job.stream,
            write: false,
            fault,
        })
}

/// Why a run command failed, once its stamps are known.
#[derive(Debug, PartialEq, Eq)]
enum Failure {
    /// An address did not map: the firmware halts with `Fault`.
    Fault {
        va: u64,
        write: bool,
        level: u8,
        vm_slot: u32,
    },
    /// The job ran too long: the firmware halts with `Timeout`.
    Timeout,
    /// Refused by GD8, or stopped by a halt: `ChannelError`.
    Refused(String),
}

/// What a command came to.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    /// Taken: the queue moves on.
    Done,
    /// It waits (a barrier, or the handoff lock): the queue stays.
    Blocked,
    /// The render thread has its job: the queue stays until it is done.
    Flying(Box<Running>),
    /// Refused by GD8 with no stamp to fail: taken with no effect, and
    /// this says why.
    Refused(String),
    /// A run command failed: the error conversation (card GZ4).
    Failed { retire: Retire, failure: Failure },
}

/// What a microsequence writes, kept until all of it succeeded.
#[derive(Debug, Default, PartialEq, Eq)]
struct Effects {
    writes: Vec<(u64, Vec<u8>)>,
    fire: Option<u32>,
}

/// A run command inside its microsequence.
#[derive(Debug, PartialEq, Eq)]
struct Running {
    /// What a vertex job leaves, or a fragment job took.
    stream: Option<Stream>,
    /// What a fragment job took and its start operation gave to the renderer.
    given: Option<Stream>,
    pipe_type: u32,
    command: u64,
    retire: Retire,
    micro: u64,
    ops: Vec<u8>,
    /// The next operation, an offset in `ops`.
    pc: usize,
    effects: Effects,
    /// The `GpuContextData` of the job's queue ([`Stream::context`]).
    context: Option<u64>,
    /// The context of the start operation and its host time.
    vm_slot: u32,
    started: u64,
}

/// The ring of a work queue: its state, its commands, its size and where the
/// firmware reads it.
#[derive(Clone, Copy, Debug)]
struct WorkRing {
    state: u64,
    ring: u64,
    size: u32,
    rptr: u32,
    wptr: u32,
}

/// The job that the render thread has, with its place in its queue (GD36).
#[derive(Debug)]
pub struct Flight {
    queue: Queue,
    ring: WorkRing,
    run: Box<Running>,
}

impl Flight {
    /// The pipe of the job.
    pub fn pipe(&self) -> u32 {
        self.queue.pipe
    }

    /// The `QueueInfo` of the job's queue.
    pub fn queue(&self) -> u64 {
        self.queue.info
    }
}

/// The firmware's side of the job path, over the guest's memory.
pub struct Engine<'a> {
    pub vm: &'a KernelVm,
    /// The renderer and the translations: `None` while a job is in the air.
    pub hardware: &'a mut Option<Hardware>,
    /// The thread of the renderer; without one a job runs in place.
    pub thread: Option<&'a RenderThread>,
    pub flight: &'a mut Option<Flight>,
    /// The machine is paused: no command starts.
    pub held: bool,
    /// The queue whose job landed: the next [`Engine::run`] goes on with it,
    /// so that a thread gives the order that a job in place gives.
    pub next: &'a mut Option<u64>,
    /// The handoff's physical address.
    pub handoff: u64,
    /// The jobs given to the renderer so far (GD35).
    pub ran: &'a mut u64,
    /// Host time in nanoseconds (GX4).
    pub clock: &'a dyn Fn() -> u64,
    /// Lines for the log, one for each refusal or oddity.
    pub notes: Vec<String>,
    /// The jobs of each pipe that completed through this engine.
    pub jobs: [u64; 3],
    /// Where the driver's interface has its fields.
    pub table: &'static Table,
    /// The kernel VAs of the globals and of `FwStatus` (card GZ4).
    pub globals: u64,
    pub fw_status: u64,
    /// The fault information register of `sgx`.
    pub fault_info: &'a AtomicU64,
    /// Lines for the log at info level: the error conversation.
    pub said: Vec<String>,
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
    /// Then the firmware takes what waits in every other pipe channel
    /// ([`Self::take_pipe_messages`]).
    pub fn pipe_doorbell(&mut self, pipes: &[[Ring; 3]], state: &mut QueueState, which: u64) {
        let (kind, set) = ((which & 3) as usize, (which >> 2) as usize);
        let Some(ring) = pipes.get(set).and_then(|rings| rings.get(kind)).copied() else {
            self.note(format!(
                "a pipe doorbell {which:#x}, which names no pipe channel"
            ));
            return;
        };
        self.take_channel(&ring, kind, state);
        self.take_pipe_messages(pipes, state);
    }

    /// The messages of every pipe channel, rung or not (card #2867, GPU
    /// YC5, mark TR): Apple's driver of 13.5 writes the pipe message of a
    /// render's fragment queue after it rang the vertex doorbell of the
    /// same render, and rings no doorbell for it (measured: the doorbells
    /// 0x10 and 0x0 and no other, and the fragment channel of priority 0
    /// with one message waiting 5 s later). It then asks for 0x85 and,
    /// when the job still waits, for the crash log, and the kernel panics
    /// in its recovery. So the firmware takes the messages of each channel
    /// whenever it looks: at a doorbell, a kick and the machine's poll.
    pub fn take_pipe_messages(&mut self, pipes: &[[Ring; 3]], state: &mut QueueState) {
        for rings in pipes {
            for (kind, ring) in rings.iter().enumerate() {
                self.take_channel(ring, kind, state);
            }
        }
    }

    /// Every message of one pipe channel, from the firmware's read pointer
    /// to the driver's write pointer.
    fn take_channel(&mut self, ring: &Ring, kind: usize, state: &mut QueueState) {
        let Some((mut rptr, wptr)) = self.pointers("a pipe channel", ring, 0x20) else {
            return;
        };
        if rptr == wptr {
            return;
        }
        while rptr != wptr {
            let at = ring.ring + u64::from(rptr) * self.table.jobs.message.size;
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
        let message = &self.table.jobs.message;
        let read = || -> Result<Queue, Fault> {
            let mut slot = [0u8; 4];
            let slot_at = at + message.event_slot;
            self.vm
                .read(slot_at, &mut slot[..message.event_slot_size])?;
            Ok(Queue {
                info: self.vm.read_u64(at + message.work_queue)?,
                pipe: self.vm.read_u32(at + message.pipe_type)?,
                event_slot: u32::from_le_bytes(slot),
            })
        };
        let queue = read().map_err(fault("a pipe message", at))?;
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
    /// for another queue's stamp lets the others run first. Nothing runs
    /// while the firmware is halted, the machine is paused or a job is in
    /// the air.
    pub fn run(&mut self, state: &mut QueueState) {
        state.builds.retain(|(_, built)| !built.is_over());
        let mut next = self.next.take();
        while self.starts(state) {
            // After a job that landed the walk goes on at its queue, and a
            // whole walk follows.
            let mut moved = next.is_some();
            let mut keep = Vec::with_capacity(state.queues.len());
            for queue in std::mem::take(&mut state.queues) {
                if next.is_some_and(|info| info != queue.info) {
                    keep.push(queue);
                    continue;
                }
                next = None;
                if !self.starts(state)
                    || state.errored.iter().any(|e| e.queue == queue.info)
                    || state.builds.iter().any(|(info, _)| *info == queue.info)
                    || state.waits_for_halt(&queue)
                {
                    keep.push(queue);
                    continue;
                }
                match self.run_queue(&queue, state) {
                    Ok((steps, empty)) => {
                        moved |= steps > 0;
                        if !empty {
                            keep.push(queue);
                        }
                    }
                    Err(why) => self.note(why),
                }
            }
            // A queue a doorbell added while these ran stays too.
            keep.append(&mut state.queues);
            state.queues = keep;
            next = None;
            if !moved {
                break;
            }
        }
    }

    /// Whether a command may start now.
    fn starts(&self, state: &QueueState) -> bool {
        state.halt.is_none() && !state.requested_halt && !self.held && self.flight.is_none()
    }

    /// A work queue's ring: its state, its ring of commands, its size and
    /// the firmware's read pointer and the driver's write pointer.
    fn queue_ring(&self, info: u64) -> Result<WorkRing, String> {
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
        let rptr = read(queue_info::GPU_RPTR)?;
        let wptr = read(queue_info::CPU_WPTR)?;
        if size == 0 || size > MAX_RING || rptr >= size || wptr >= size {
            return Err(format!(
                "a work queue at {info:#x} with a ring of {size} and pointers {rptr} and {wptr}"
            ));
        }
        Ok(WorkRing {
            state: ring_state,
            ring,
            size,
            rptr,
            wptr,
        })
    }

    /// The driver frees a command's ring entry by the done pointer.
    fn advance(&self, ring_state: u64, rptr: u32) -> Result<(), String> {
        for offset in [queue_info::GPU_RPTR, queue_info::GPU_DONEPTR] {
            self.vm
                .write_u32(ring_state + offset, rptr)
                .map_err(fault("a work queue's ring state", ring_state))?;
        }
        Ok(())
    }

    /// Run one queue's commands from the firmware's read pointer to the
    /// driver's write pointer, or to the first that waits, fails or flies.
    /// How many it took, and whether the queue is empty after.
    fn run_queue(&mut self, queue: &Queue, state: &mut QueueState) -> Result<(u32, bool), String> {
        let mut ring = self.queue_ring(queue.info)?;
        let mut steps = 0;
        while ring.rptr != ring.wptr {
            let slot = ring.ring + u64::from(ring.rptr) * 8;
            let command = self
                .vm
                .read_u64(slot)
                .map_err(fault("a work queue's ring", slot))?;
            let step = match self.command(queue, command, state) {
                Step::Flying(run) => {
                    *self.flight = Some(Flight {
                        queue: *queue,
                        ring,
                        run,
                    });
                    break;
                }
                step => step,
            };
            let before = ring.rptr;
            let goes_on = self.stepped(queue, &mut ring, step, state)?;
            steps += u32::from(ring.rptr != before);
            if !goes_on {
                break;
            }
        }
        Ok((steps, ring.rptr == ring.wptr))
    }

    /// What a command came to moves its queue. `true` when the queue goes on
    /// with the command after it.
    fn stepped(
        &mut self,
        queue: &Queue,
        ring: &mut WorkRing,
        step: Step,
        state: &mut QueueState,
    ) -> Result<bool, String> {
        let goes_on = match step {
            Step::Blocked | Step::Flying(_) => return Ok(false),
            Step::Done => true,
            Step::Refused(why) => {
                self.note(why);
                true
            }
            Step::Failed { retire, failure } => {
                // Without the words of a halt on a job each failure is told as
                // a refusal.
                let failure = match failure {
                    Failure::Refused(_) => failure,
                    failed if self.table.halt_words.job.is_some() => failed,
                    failed => Failure::Refused(format!("a job failed: {failed:?}")),
                };
                if let Failure::Refused(why) = failure {
                    // The queue waits on this command for RecoverChannel.
                    self.channel_error(state, queue, retire, why);
                    return Ok(false);
                }
                self.halt(state, queue, retire, failure);
                false
            }
        };
        ring.rptr = (ring.rptr + 1) % ring.size;
        self.advance(ring.state, ring.rptr)?;
        Ok(goes_on)
    }

    /// The render thread is done with the job in the air: the rest of its
    /// microsequence, its stamps, and its queue moves on. Every write of the
    /// job is in guest memory since the renderer returned, so the stamps come
    /// after them.
    pub fn land(&mut self, state: &mut QueueState, landed: Landed) {
        *self.hardware = Some(landed.hardware);
        let Some(mut flight) = self.flight.take() else {
            return;
        };
        let result = match landed.result {
            Err(RenderError::Builds(built)) if !state.no_waits => {
                self.put_back(state, flight, built);
                return;
            }
            Err(waits @ RenderError::Builds(_)) => Err(RenderError::Stopped(format!(
                "{waits}, for longer than the driver waits (G2675)"
            ))),
            result => result,
        };
        let result = self
            .started(&flight.run, result)
            .and_then(|()| self.microsequence(&mut flight.run));
        let step = match result {
            // A second start operation of the same command.
            Ok(false) => {
                *self.flight = Some(flight);
                return;
            }
            result => self.ended(*flight.run, result.map(|_| ()), state),
        };
        self.count(&flight.queue, &step);
        let info = flight.queue.info;
        let mut gone = false;
        if let Err(why) = self.stepped(&flight.queue, &mut flight.ring, step, state) {
            self.note(why);
            gone = true;
        }
        // A job that failed halts the firmware, and no walk goes on: an empty
        // queue leaves here, and the next walk is a whole one, as in place.
        let halted = state.halt.is_some();
        if halted {
            gone |= self.queue_ring(info).is_ok_and(|r| r.rptr == r.wptr);
        }
        if gone {
            state.queues.retain(|q| q.info != info);
        }
        *self.next = (!halted).then_some(info);
    }

    /// The job in the air waits for a pipeline of the host (G2670): it is at
    /// the head of its queue as before its start, with none of its stamps
    /// written, and the jobs of the other queues go on.
    fn put_back(&mut self, state: &mut QueueState, flight: Flight, built: Built) {
        let memory = self.vm.memory().clone();
        let handoff = Handoff::new(&memory, self.handoff);
        handoff.set_current_slot(0);
        handoff.unlock();
        let queue = flight.queue.info;
        if let Some(stream) = flight.run.given {
            state.put_back.push(PutBack {
                queue,
                command: flight.run.command,
                stream,
            });
        }
        state.builds.push((queue, built));
    }

    /// The jobs of each pipe that completed.
    fn count(&mut self, queue: &Queue, step: &Step) {
        if *step == Step::Done {
            self.jobs[queue.pipe as usize] += 1;
        }
    }

    fn command(&mut self, queue: &Queue, command: u64, state: &mut QueueState) -> Step {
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
            command::BARRIER => self.barrier(queue, command, state),
            // The tiler's buffers are the firmware's business, and the
            // model does not tile (GD3, GX3).
            command::INIT_BUFFER if fits => Step::Done,
            command::RUN_VERTEX | command::RUN_FRAGMENT | command::RUN_COMPUTE if fits => {
                let Some(fields) = self.table.jobs.commands[queue.pipe as usize] else {
                    return Step::Refused(format!(
                        "a job at {command:#x} on pipe {}: the model does not know the jobs of this pipe in this firmware interface",
                        queue.pipe
                    ));
                };
                let step = self.job(queue, queue.pipe, command, fields, state);
                self.count(queue, &step);
                step
            }
            tag if queue.pipe == pipe::VERTEX && self.table.jobs.tiler_buffer == Some(tag) => {
                Step::Done
            }
            tag if let Some((signal, fields)) = self.table.jobs.signal
                && tag == signal =>
            {
                self.job(queue, NO_PIPE, command, fields, state)
            }
            command::RUN_BLITTER if queue.pipe == pipe::FRAGMENT => {
                let Some(fields) = self.table.jobs.blitter else {
                    return Step::Refused(format!(
                        "a RunBlitter at {command:#x}, which the model does not know in this firmware interface"
                    ));
                };
                let step = self.job(queue, queue.pipe, command, fields, state);
                self.count(queue, &step);
                step
            }
            _ => Step::Refused(format!(
                "a command of type {tag} at {command:#x} on a work queue of pipe {}",
                queue.pipe
            )),
        }
    }

    /// A barrier waits until the firmware stamp it names reaches its
    /// value.
    fn barrier(&mut self, queue: &Queue, command: u64, state: &mut QueueState) -> Step {
        use layout::barrier::*;
        let read = || -> Result<(u64, u32, u32), Fault> {
            let stamp = self.vm.read_u64(command + WAIT_STAMP)?;
            let want = self.vm.read_u32(command + self.table.jobs.wait_value)?;
            Ok((stamp, self.vm.read_u32(stamp)?, want))
        };
        match read() {
            Ok((stamp, now, want)) if stamp_reached(now, want) => {
                if queue.pipe == pipe::FRAGMENT {
                    if state.passed.len() == MAX_PASSED {
                        state.passed.remove(0);
                    }
                    state.passed.push(Passed {
                        queue: queue.info,
                        stamp,
                        value: want,
                        context: self.context_of(queue.info),
                    });
                }
                Step::Done
            }
            Ok(_) => Step::Blocked,
            Err(f) => Step::Refused(format!("a barrier at {command:#x}: {f}")),
        }
    }

    /// What the job owes the driver: its `JobMeta`'s stamp, value and
    /// slot.
    fn meta(&self, meta: u64) -> Result<Retire, String> {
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
        Ok(Retire {
            stamp,
            value,
            slot,
            fw_stamp: None,
        })
    }

    /// Every operation of the microsequence is one the driver emits, of
    /// its size, inside it; the finalize operation's firmware stamp; and
    /// where the microsequence ends: after its `RetireStamp`, m1n1's
    /// `EndCmd`, or at the end of its size. Card #2860 (GPU YC4c): Apple's
    /// driver gives a microsequence a size past its end, and what follows
    /// the end is no operation (m1n1's `MicroSequence` reads to the end
    /// operation and no further).
    fn check_microsequence(
        &self,
        micro: u64,
        ops: &[u8],
    ) -> Result<(Option<(u64, u32)>, usize), String> {
        let mut pc = 0usize;
        let mut fw_stamp = None;
        let mut previous = None;
        while pc < ops.len() {
            let Some(word) = ops.get(pc..pc + 4) else {
                return Err(format!(
                    "the microsequence at {micro:#x} ends inside an operation"
                ));
            };
            let word = u32::from_le_bytes(word.try_into().unwrap());
            let code = word & 0xff;
            let at = micro + pc as u64;
            if word == 0 {
                return Err(format!("an empty operation at {at:#x}"));
            }
            let Some(Op { size, does, .. }) = self.table.jobs.op(code) else {
                let after = previous
                    .map(|code: u32| format!(" (after operation {code:#x})"))
                    .unwrap_or_default();
                return Err(format!(
                    "operation {code:#x} at {at:#x}{after}, which the driver does not emit"
                ));
            };
            if pc + size as usize > ops.len() {
                return Err(format!(
                    "operation {code:#x} at {at:#x} runs past its microsequence"
                ));
            }
            if let Does::Finalize {
                fw_stamp: stamp,
                stamp_value: value,
            } = does
            {
                let field = |offset: u64, len: usize| {
                    let start = pc + offset as usize;
                    let mut bytes = [0u8; 8];
                    bytes[..len].copy_from_slice(&ops[start..start + len]);
                    u64::from_le_bytes(bytes)
                };
                fw_stamp = Some((field(stamp, 8), field(value, 4) as u32));
            }
            pc += size as usize;
            if does == Does::Retire {
                break;
            }
            previous = Some(code);
        }
        Ok((fw_stamp, pc))
    }

    /// A run command: its microsequence, operation by operation, with the
    /// handoff lock held and its context bound for the whole job (GP-a
    /// step 5).
    fn job(
        &mut self,
        queue: &Queue,
        pipe_type: u32,
        command: u64,
        fields: Command,
        state: &mut QueueState,
    ) -> Step {
        let header = || -> Result<(u32, u64, u32), Fault> {
            Ok((
                self.vm.read_u32(command + fields.vm_slot)?,
                self.vm.read_u64(command + fields.microsequence)?,
                self.vm.read_u32(command + fields.microsequence_size)?,
            ))
        };
        let (vm_slot, micro, size) = match header() {
            Ok(fields) => fields,
            Err(f) => return Step::Refused(format!("a job at {command:#x}: {f}")),
        };
        let blit = pipe_type == pipe::FRAGMENT && self.table.jobs.blitter == Some(fields);
        let mut retire = match self.meta(command + fields.meta) {
            Ok(retire) => retire,
            Err(why) => return Step::Refused(why),
        };
        let refused = |retire: Retire, why: String| Step::Failed {
            retire,
            failure: Failure::Refused(why),
        };
        if size == 0 || size > MAX_MICROSEQ {
            return refused(
                retire,
                format!("a job at {command:#x} with a microsequence of {size} bytes"),
            );
        }
        let size = size + blit as u32 * layout::blitter::MICROSEQUENCE_REST;
        let mut ops = vec![0u8; size as usize];
        if let Err(f) = self.vm.read(micro, &mut ops) {
            return refused(retire, format!("the microsequence at {micro:#x}: {f}"));
        }
        match self.check_microsequence(micro, &ops) {
            Ok((fw_stamp, end)) => {
                retire.fw_stamp = fw_stamp;
                ops.truncate(end);
            }
            Err(why) => return refused(retire, why),
        }
        let memory = self.vm.memory().clone();
        let handoff = Handoff::new(&memory, self.handoff);
        if !handoff.try_lock() {
            return Step::Blocked;
        }
        if let Some(late) = &self.vm.late {
            late.begins();
        }
        let mut stream = None;
        if pipe_type == pipe::FRAGMENT {
            // G2561: a RunBlitter has no draws. The stream is for the render.
            if !blit {
                stream = state.stream_for(queue.info, command, vm_slot);
            }
            state.passed.retain(|p| p.queue != queue.info);
        }
        let mut run = Box::new(Running {
            stream,
            given: None,
            pipe_type,
            command,
            retire,
            micro,
            ops,
            pc: 0,
            effects: Effects::default(),
            context: self.context_of(queue.info),
            vm_slot,
            started: 0,
        });
        let result = match self.hardware().users.begin_job(vm_slot) {
            Ok(()) => {
                handoff.set_current_slot(vm_slot);
                self.microsequence(&mut run)
            }
            Err(f) => Err(Failure::Refused(format!(
                "the context {vm_slot} of a job at {command:#x}: {f}"
            ))),
        };
        if result == Ok(false) {
            return Step::Flying(run);
        }
        self.ended(*run, result.map(|_| ()), state)
    }

    /// The hardware, which is here whenever a command starts.
    pub(super) fn hardware(&mut self) -> &mut Hardware {
        self.hardware.as_mut().expect("no job is in the air")
    }

    /// The microsequence of a run command is over, or failed.
    fn ended(&mut self, run: Running, result: Result<(), Failure>, state: &mut QueueState) -> Step {
        let memory = self.vm.memory().clone();
        let handoff = Handoff::new(&memory, self.handoff);
        let retire = run.retire;
        // The job is over: the firmware uses no context, so the driver may
        // drop the job's VM without finding its slot in use (`VmInner`'s
        // drop in `mmu.rs`, card GZ4).
        handoff.set_current_slot(0);
        handoff.unlock();
        if let Some(mut stream) = run.stream
            && run.pipe_type == pipe::VERTEX
            && result.is_ok()
        {
            stream.stamps = vec![(retire.stamp, retire.value)];
            stream.stamps.extend(retire.fw_stamp);
            if state.streams.len() == MAX_STREAMS {
                state.streams.remove(0);
                self.note(format!(
                    "more than {MAX_STREAMS} vertex jobs with no fragment job; the oldest is dropped"
                ));
            }
            state.streams.push(stream);
        }
        let result = result.and_then(|()| self.apply(run.effects, &mut state.fired));
        if let (Some(late), Ok(())) = (&self.vm.late, &result) {
            let kinds = ["vertex", "fragment", "compute"];
            let kind = kinds.get(run.pipe_type as usize).unwrap_or(&"signal");
            late.ends(format!("the {kind} job at {:#x}", run.command));
        }
        match result {
            Ok(()) => Step::Done,
            Err(failure) => Step::Failed { retire, failure },
        }
    }

    /// The microsequence's writes, when every one of them maps, and the
    /// slot it fires.
    fn apply(&mut self, effects: Effects, fired: &mut [u32; 4]) -> Result<(), Failure> {
        for (va, bytes) in &effects.writes {
            for at in [*va, va + bytes.len() as u64 - 1] {
                self.vm.translate(at).map_err(|f| {
                    Failure::Refused(format!("a stamp or timestamp at {va:#x}: {f}"))
                })?;
            }
        }
        for (va, bytes) in &effects.writes {
            self.vm
                .write(*va, bytes)
                .map_err(|f| Failure::Refused(format!("a stamp or timestamp at {va:#x}: {f}")))?;
        }
        if let Some(slot) = effects.fire {
            fired[slot as usize / 32] |= 1 << (slot % 32);
        }
        Ok(())
    }

    /// The operations from `run.pc` on. `false` when the render thread took
    /// the job of a start operation: the rest runs when it is done
    /// ([`Engine::land`]).
    fn microsequence(&mut self, run: &mut Running) -> Result<bool, Failure> {
        let refused = Failure::Refused;
        // check_microsequence took every operation's code and size.
        while run.pc < run.ops.len() {
            let pc = run.pc;
            let header = u32::from_le_bytes(run.ops[pc..pc + 4].try_into().unwrap());
            let code = header & 0xff;
            let Op { size, does, .. } = self.table.jobs.op(code).expect("checked");
            let at = run.micro + pc as u64;
            run.pc += size as usize;
            match does {
                Does::Start { .. } | Does::StartBlit { .. } => {
                    let job = match does {
                        Does::StartBlit { vm_slot } => self.start_blit(run, vm_slot, at)?,
                        does => self.start(run, does, at)?,
                    };
                    if !self.hand(run, job, at)? {
                        return Ok(false);
                    }
                }
                Does::Finalize {
                    fw_stamp: stamp,
                    stamp_value: value,
                } => {
                    let stamp = self
                        .vm
                        .read_u64(at + stamp)
                        .map_err(fault("a finalize operation", at))
                        .map_err(refused)?;
                    let value = self
                        .vm
                        .read_u32(at + value)
                        .map_err(fault("a finalize operation", at))
                        .map_err(refused)?;
                    run.effects
                        .writes
                        .push((stamp, value.to_le_bytes().to_vec()));
                }
                // The renderer finished the job in its start operation.
                Does::Wait => {}
                Does::Timestamp => self
                    .timestamp(header, at, &mut run.effects)
                    .map_err(refused)?,
                Does::Retire => {
                    let retire = run.retire;
                    run.effects
                        .writes
                        .push((retire.stamp, retire.value.to_le_bytes().to_vec()));
                    run.effects.fire = Some(retire.slot);
                }
            }
        }
        Ok(true)
    }

    /// The job of a `RunBlitter` (G2561): a kernel over the tiles of a pass,
    /// whose fields are in the command. A field that has no use here is 0.
    fn start_blit(&mut self, run: &Running, slot: u64, at: u64) -> Result<Job, Failure> {
        use layout::{blitter, fragment};
        let command = run.command;
        let params = command + blitter::PARAMS;
        let read = || -> Result<(u32, u64, [f32; 2], u32, Fragment), Fault> {
            let side = |n: u64| self.vm.read_u32(command + blitter::SIDES + 4 * n);
            let config = self.vm.read_u32(params + fragment::UTILE_CONFIG)?;
            Ok((
                self.vm.read_u32(at + slot)?,
                self.vm.read_u64(command + blitter::TILE_LIST)?,
                [f32::from_bits(side(0)?), f32::from_bits(side(1)?)],
                self.vm.read_u32(command + blitter::TILES)?,
                Fragment {
                    width: 0,
                    height: 0,
                    usc_base: self.vm.read_u64(command + blitter::USC_EXEC_BASE)?,
                    eot_usc: self.vm.read_u32(command + blitter::EOT_USC)?,
                    bg_usc: self.vm.read_u32(params + fragment::BG_USC)?,
                    zs: ZsWords {
                        isp_ctl: self.vm.read_u32(params + fragment::ISP_CTL)?,
                        ..ZsWords::default()
                    },
                    sampler_heap: 0,
                    sampler_count: 0,
                    multisamplectl: self.vm.read_u64(params + fragment::PPP_MULTISAMPLECTL)?,
                    oclqry_base: 0,
                    tile_size: tile_size(config),
                    samples: pass_samples(config),
                },
            ))
        };
        let (vm_slot, stream, sides, tiles, mut pass) = read()
            .map_err(fault("a RunBlitter", command))
            .map_err(Failure::Refused)?;
        [pass.width, pass.height] =
            blit_size(sides, tiles, pass.tile_size).map_err(Failure::Refused)?;
        Ok(Job {
            pipe: pipe::COMPUTE,
            command,
            vm_slot,
            stream,
            usc_base: pass.usc_base,
            attachments: Vec::new(),
            fragment: Some(pass),
            sampler_heap: 0,
            sampler_count: 0,
            layers: 1,
        })
    }

    /// The job that a start operation names.
    fn start(&mut self, run: &mut Running, does: Does, at: u64) -> Result<Job, Failure> {
        let (pipe_type, command) = (run.pipe_type, run.command);
        let refused = Failure::Refused;
        let Does::Start {
            pipe: want,
            params1: params,
            vm_slot: slot,
            attachments,
        } = does
        else {
            unreachable!("a start operation");
        };
        if want != pipe_type {
            return Err(refused(format!(
                "a start operation of pipe {want} at {at:#x} in a job of {}",
                match pipe_type {
                    NO_PIPE => "no pipe".into(),
                    pipe_type => format!("pipe {pipe_type}"),
                }
            )));
        }
        let read = || -> Result<(u32, u64, u32), Fault> {
            Ok((
                self.vm.read_u32(at + slot)?,
                self.vm.read_u64(at + params)?,
                match attachments {
                    Some(list) => self.vm.read_u32(at + list + op::ATTACHMENTS_COUNT)?,
                    None => 0,
                },
            ))
        };
        let (vm_slot, params, count) = read()
            .map_err(fault("a start operation", at))
            .map_err(refused)?;
        if count > op::MAX_ATTACHMENTS {
            return Err(refused(format!(
                "a start operation at {at:#x} with {count} attachments"
            )));
        }
        let mut list = Vec::with_capacity(count as usize);
        for n in 0..u64::from(count) {
            let entry = at + attachments.unwrap_or(0) + n * op::ATTACHMENT_SIZE;
            let read = || -> Result<(u64, u32), Fault> {
                Ok((self.vm.read_u64(entry)?, self.vm.read_u32(entry + 8)?))
            };
            list.push(
                read()
                    .map_err(fault("an attachment", entry))
                    .map_err(refused)?,
            );
        }
        let stream = match want {
            pipe::VERTEX => Some((
                params + layout::vertex::VDM_CTRL_STREAM_BASE,
                "the vertex job's parameters",
            )),
            pipe::COMPUTE => Some((
                params + layout::compute::CDM_CTRL_STREAM_BASE,
                "the compute job's parameters",
            )),
            _ => None,
        };
        let stream = match stream {
            Some((va, what)) => self
                .vm
                .read_u64(va)
                .map_err(fault(what, va))
                .map_err(refused)?,
            None => 0,
        };
        let layers = if want == pipe::VERTEX {
            let va = params + layout::vertex::TA_RENDER_TARGET_MAX;
            layers_of(
                self.vm
                    .read_u32(va)
                    .map_err(fault("the vertex job's tiling parameters", va))
                    .map_err(refused)?,
            )
        } else {
            1
        };
        let usc_base = if want == pipe::COMPUTE {
            let va = params + layout::compute::USC_EXEC_BASE;
            self.vm
                .read_u64(va)
                .map_err(fault("the compute job's parameters", va))
                .map_err(refused)?
        } else {
            0
        };
        let fragment = if want == pipe::FRAGMENT {
            Some(self.fragment(at, params).map_err(refused)?)
        } else {
            None
        };
        let samplers = self.table.jobs.commands[pipe_type as usize].and_then(|c| c.samplers);
        let heap = || -> Result<(u64, u32), Fault> {
            let Some((heap, count)) = samplers else {
                return Ok((0, 0));
            };
            Ok((
                self.vm.read_u64(command + heap)?,
                self.vm.read_u32(command + count)?,
            ))
        };
        let (sampler_heap, sampler_count) = heap()
            .map_err(fault("the command's encoder parameters", command))
            .map_err(refused)?;
        let fragment = fragment.map(|f| Fragment {
            sampler_heap,
            sampler_count,
            ..f
        });
        let (stream, layers) = match (want, run.stream.take()) {
            // GD3: the fragment job walks the stream of its vertex job.
            (pipe::FRAGMENT, Some(left)) => {
                let what = (left.address, left.layers);
                run.given = Some(left);
                what
            }
            _ => (stream, layers),
        };
        if want == pipe::VERTEX && stream != 0 {
            run.stream = Some(Stream {
                vm_slot,
                address: stream,
                layers,
                stamps: Vec::new(),
                context: run.context,
            });
        }
        Ok(Job {
            pipe: pipe_type,
            command,
            vm_slot,
            stream,
            usc_base,
            attachments: list,
            fragment,
            sampler_heap,
            sampler_count,
            layers,
        })
    }

    /// Hand the job of a start operation to the renderer: `true` when the job
    /// is done, `false` when the render thread has it.
    fn hand(&mut self, run: &mut Running, job: Job, at: u64) -> Result<bool, Failure> {
        let vm_slot = job.vm_slot;
        if let Err(why) = self.hardware().users.bind(vm_slot) {
            return Err(Failure::Refused(format!(
                "the context {vm_slot} of a start operation at {at:#x}: {why}"
            )));
        }
        *self.ran += 1;
        run.vm_slot = vm_slot;
        run.started = (self.clock)();
        if let Some(thread) = self.thread {
            let hardware = self.hardware.take().expect("no job is in the air");
            thread.fly(job, hardware);
            return Ok(false);
        }
        let hardware = self.hardware();
        let result = hardware.renderer.run(&job, &mut hardware.users);
        self.started(run, result).map(|()| true)
    }

    /// What the renderer said of the job of a start operation.
    fn started(&mut self, run: &Running, result: Result<(), RenderError>) -> Result<(), Failure> {
        let (pipe_type, command, vm_slot) = (run.pipe_type, run.command, run.vm_slot);
        let took = (self.clock)().saturating_sub(run.started);
        match result {
            // GD32: a job that returns `Ok` is answered `Ok`. It passed
            // the deadline only in a submission that nothing can stop, its
            // first or its last: one line says so.
            Ok(()) if took > JOB_DEADLINE_NS => {
                self.note(format!(
                    "a job of pipe {pipe_type} at {command:#x} took {took} ns on the host, past its deadline of {JOB_DEADLINE_NS} ns in its first or last submission; it is answered Ok"
                ));
                Ok(())
            }
            Ok(()) => {
                log::debug!(
                    "apple/agx: a job of pipe {pipe_type} at {command:#x} ran {took} ns on the host, answered Ok"
                );
                Ok(())
            }
            Err(RenderError::Fault { va, write, fault }) => {
                self.said.push(format!(
                    "a fault: a job of pipe {pipe_type} in context {vm_slot}: {}",
                    RenderError::Fault { va, write, fault }
                ));
                Err(Failure::Fault {
                    va,
                    write,
                    level: match fault {
                        Fault::NotMapped(level) => level,
                        _ => 0,
                    },
                    vm_slot,
                })
            }
            Err(RenderError::Refused(why)) => Err(Failure::Refused(format!("the renderer: {why}"))),
            Err(lost @ (RenderError::Lost(_) | RenderError::Late(_))) => {
                self.note(format!(
                    "a job of pipe {pipe_type} at {command:#x} after {took} ns on the host: {lost}"
                ));
                Err(Failure::Timeout)
            }
            // The answer that the driver recovers from (card #3220).
            Err(RenderError::Stopped(why)) => Err(Failure::Refused(why)),
            // Only a job of the render thread can wait ([`Self::land`]).
            Err(waits @ RenderError::Builds(_)) => {
                Err(Failure::Refused(format!("the renderer: {waits}")))
            }
        }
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
                bg_usc: self.vm.read_u32(params1 + BG_USC)?,
                zs: ZsWords {
                    scissor_base: self.vm.read_u64(params1 + SCISSOR_BASE)?,
                    dbias_base: self.vm.read_u64(params1 + DBIAS_BASE)?,
                    isp_ctl: self.vm.read_u32(params1 + ISP_CTL)?,
                    zls_ctrl: self.vm.read_u64(params1 + ZLS_CTRL)?,
                    z_load: self.vm.read_u64(params1 + Z_LOAD)?,
                    z_store: self.vm.read_u64(params1 + Z_STORE)?,
                    s_load: self.vm.read_u64(params1 + S_LOAD)?,
                    s_store: self.vm.read_u64(params1 + S_STORE)?,
                    z_stride: self.vm.read_u64(params1 + Z_LOAD_STRIDE)?,
                    s_stride: self.vm.read_u64(params1 + S_LOAD_STRIDE)?,
                    z_load_comp: self.vm.read_u64(params1 + Z_LOAD_COMP)?,
                    z_store_comp: self.vm.read_u64(params1 + Z_STORE_COMP)?,
                    s_load_comp: self.vm.read_u64(params1 + S_LOAD_COMP)?,
                    s_store_comp: self.vm.read_u64(params1 + S_STORE_COMP)?,
                    z_comp_stride: self.vm.read_u64(params1 + Z_LOAD_COMP_STRIDE)?,
                    s_comp_stride: self.vm.read_u64(params1 + S_LOAD_COMP_STRIDE)?,
                    bg_depth: self.vm.read_u32(params2 + BG_DEPTH)?,
                    bg_vals: self.vm.read_u32(params2 + BG_VALS)?,
                },
                sampler_heap: 0,
                sampler_count: 0,
                multisamplectl: self.vm.read_u64(params1 + PPP_MULTISAMPLECTL)?,
                oclqry_base: self.vm.read_u64(params1 + OCLQRY_BASE)?,
                tile_size: tile_size(self.vm.read_u32(params1 + UTILE_CONFIG)?),
                samples: pass_samples(self.vm.read_u32(params1 + UTILE_CONFIG)?),
            })
        };
        read().map_err(fault("the fragment job's parameters", params1))
    }

    /// A timestamp operation writes host time where the job's timestamp
    /// pointers say: the kernel's, through the field it names, and the
    /// user's of the start or the end.
    fn timestamp(&mut self, header: u32, at: u64, effects: &mut Effects) -> Result<(), String> {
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
        // Card #2860 (GPU YC4c): Apple's driver of 13.5 leaves the user
        // timestamp pointers of a timestamp operation 0 (run h2). A
        // pointer of 0 is no place to write, as a target of 0 is not:
        // the firmware writes nothing for it.
        let deref = |pointer: u64, offset: u64, what: &'static str| {
            if pointer == 0 {
                return Ok(0);
            }
            self.vm
                .read_u64(pointer + offset)
                .map_err(fault(what, pointer))
        };
        let kernel = deref(update, 0, "the timestamp pointers")?;
        let user = deref(
            user,
            if start { 0 } else { 8 },
            "the user timestamp pointers",
        )?;
        let bytes = now.to_le_bytes().to_vec();
        if start && command_time != 0 {
            effects.writes.push((command_time, bytes.clone()));
        }
        for target in [kernel, user] {
            if target != 0 {
                effects.writes.push((target, bytes.clone()));
            }
        }
        Ok(())
    }

    fn push_event(&mut self, state: &mut QueueState, event: Event) {
        if state.events.len() >= MAX_EVENTS {
            self.note(format!(
                "an event {event:?} past the {MAX_EVENTS} the model keeps"
            ));
        } else {
            state.events.push(event);
        }
    }

    /// A job faulted or ran too long: the fault information, the job's
    /// stamp among the pending stamps, the halt flags of `FwStatus`, and
    /// the event.
    fn halt(&mut self, state: &mut QueueState, queue: &Queue, retire: Retire, failure: Failure) {
        let cause = match failure {
            Failure::Fault {
                va,
                write,
                level,
                vm_slot,
            } => {
                let unit = FAULT_UNITS[queue.pipe as usize % 3];
                self.fault_info.store(
                    fault_info(va, write, level, unit, vm_slot),
                    Ordering::SeqCst,
                );
                HaltCause::Fault
            }
            _ => HaltCause::Timeout,
        };
        let pending = self.pend(retire);
        let halted = self.table.halt_words.job.as_ref().map(|job| job.halted);
        if let Err(f) = halted.map_or(Ok(()), |word| self.tell_halt(word, None)) {
            self.note(format!("the firmware status does not map: {f}"));
        }
        let event = match cause {
            HaltCause::Fault => Event::Fault,
            HaltCause::Timeout => {
                state.timeouts = state.timeouts.wrapping_add(1);
                Event::Timeout {
                    counter: state.timeouts,
                    slot: retire.slot,
                }
            }
        };
        self.said.push(format!(
            "the firmware halts on a job of pipe {} with {cause:?} (slot {}, value {:#x})",
            queue.pipe, retire.slot, retire.value
        ));
        self.push_event(state, event);
        state.halt = Some(Halt {
            cause,
            retire,
            pending,
        });
    }

    /// The job's stamp in the first free entry of the globals' pending
    /// stamps, which the driver fails and clears.
    fn pend(&mut self, retire: Retire) -> Option<u32> {
        let info = globals::PENDING_VALID | retire.slot << globals::PENDING_SLOT_SHIFT;
        for n in 0..globals::PENDING_STAMP_COUNT {
            let at =
                self.globals + globals::PENDING_STAMPS + u64::from(n) * globals::PENDING_STAMP_SIZE;
            match self.vm.read_u32(at) {
                Ok(word) if word & globals::PENDING_VALID != 0 => continue,
                Ok(_) => {
                    let written = self
                        .vm
                        .write_u32(at + 4, retire.value)
                        .and_then(|()| self.vm.write_u32(at, info));
                    return match written {
                        Ok(()) => Some(n),
                        Err(f) => {
                            self.note(format!("the pending stamps do not map: {f}"));
                            None
                        }
                    };
                }
                Err(f) => {
                    self.note(format!("the pending stamps do not map: {f}"));
                    return None;
                }
            }
        }
        self.note("every pending stamp is taken".into());
        None
    }

    /// The driver asks the firmware to halt (card #2860, GPU YC4c). Its request
    /// has a `number`, and it does not go on before the count of the halts is
    /// one more (card #3581 for 27.3.1, card #3673 for 13.5, TR). No job is in
    /// the air here.
    ///
    /// `flew`: a job was in the air at the request, and is over now. Then the
    /// firmware counts the request and runs on, and a stopped job has its error
    /// event: the driver recovers the one queue alone (runs c3581a6 and
    /// c3581a7, TR). With no job in the air 27.3.1 gets a stop in stages, after
    /// which its driver empties the rings of all queues. The driver of 13.5 has
    /// no such answer: it ends no halt by itself while work waits in its queues
    /// (run c3220b5, TR), so its firmware runs on there too.
    pub fn halt_on_request(&mut self, state: &mut QueueState, number: u64, flew: bool) {
        if state.halt.is_some() {
            self.said
                .push("the driver asks for a halt: the firmware is halted on a job already".into());
            return;
        }
        if self.table.halt_words.stage.is_none() || flew && !state.requested_halt {
            match self.count_halt(Some(number)) {
                Ok(()) => self.said.push(
                    "the job of the driver's halt request is over: the firmware runs on".into(),
                ),
                Err(f) => self.note(format!("the firmware status does not map: {f}")),
            }
            return;
        }
        let again = state.requested_halt;
        self.stop(state);
        if let Err(f) = self.tell_halt(self.table.halt_words.requested, Some(number)) {
            self.note(format!("the firmware status does not map: {f}"));
            return;
        }
        state.requested_halt = true;
        if !again {
            self.said
                .push("the firmware halts at the driver's request".into());
        }
    }

    /// The driver's request for a halt has no answer yet, and the count says so.
    /// The number of the request stays when the driver recovered one queue
    /// alone (card #3673, TR), so the count can hold the answer of the request
    /// before. That would tell the driver that the firmware is done with a job
    /// that still runs and writes. So the count goes back to the number.
    pub fn halt_is_open(&mut self, state: &QueueState, number: u64) {
        let count = self.fw_status + self.table.halt_words.count;
        let answer = number.wrapping_add(1);
        if state.halt.is_none()
            && self.vm.read_u64(count) == Ok(answer)
            && let Err(f) = self.vm.write_u64(count, number)
        {
            self.note(format!("the firmware status does not map: {f}"));
        }
    }

    /// The firmware is halted and the driver set `resume`: the fault
    /// information goes, the halted job retires, and the queues run
    /// again. `true` when it resumed.
    pub fn resume(&mut self, state: &mut QueueState) -> bool {
        if let Some(word) = self.table.halt_words.stage {
            return state.requested_halt && self.next_stage(state, word);
        }
        let Some(halt) = state.halt else {
            return self.end_old_halt(state);
        };
        if !self.driver_resumes() {
            return false;
        }
        self.fault_info.store(0, Ordering::SeqCst);
        if let Some(n) = halt.pending {
            // The driver clears what it read; an entry it did not read
            // goes too.
            let at =
                self.globals + globals::PENDING_STAMPS + u64::from(n) * globals::PENDING_STAMP_SIZE;
            let _ = self.vm.write_u64(at, 0);
        }
        self.retire_now(halt.retire, halt.retire.value, &mut state.fired);
        state.halt = None;
        self.said.push(format!(
            "the firmware resumes after {:?}: slot {} retires",
            halt.cause, halt.retire.slot
        ));
        true
    }

    /// The firmware of 13.5 halts at no request since card #3673, but a snapshot
    /// of an older version can hold such a halt. Its driver sets no `resume` for
    /// it (card #2860, TR), so the firmware runs on by itself and clears
    /// `halted` (card #3747). `true` when there was one.
    fn end_old_halt(&mut self, state: &mut QueueState) -> bool {
        if !std::mem::take(&mut state.requested_halt) {
            return false;
        }
        let halted = self.fw_status + self.table.halt_words.requested;
        if let Err(f) = self.vm.write_u32(halted, 0) {
            self.note(format!("the firmware status does not map: {f}"));
        }
        self.said
            .push("the firmware runs on after the requested halt of an older snapshot".into());
        true
    }

    /// The firmware counts a halt and sets its word at `halted`.
    fn tell_halt(&self, halted: u64, number: Option<u64>) -> Result<(), Fault> {
        self.count_halt(number)?;
        self.vm.write_u32(self.fw_status + halted, 1)
    }

    /// The count follows the number of the request, where it has one.
    fn count_halt(&self, number: Option<u64>) -> Result<(), Fault> {
        let count = self.fw_status + self.table.halt_words.count;
        let before = number.map_or_else(|| self.vm.read_u64(count), Ok)?;
        self.vm.write_u64(count, before.wrapping_add(1))
    }

    /// The firmware stops at the driver's request, where a stop has stages. An
    /// error event stops nothing: the driver answers it with `RecoverChannel`
    /// alone (card #3581, run c3581a4, mark TR).
    fn stop(&mut self, state: &mut QueueState) {
        let Some(word) = self.table.halt_words.stage else {
            return;
        };
        if state.requested_halt {
            return;
        }
        if let Err(f) = self.vm.write_u32(self.fw_status + word, stage::STOPPED) {
            self.note(format!("the firmware status does not map: {f}"));
            return;
        }
        state.requested_halt = true;
    }

    /// The driver restarted a queue in a stop: it completed the jobs and
    /// emptied the ring by itself, sends no `RecoverChannel`, and uses the
    /// queue again (card #3581, run c3581a5, mark TR). So the queue waits for
    /// nothing.
    fn drop_restarted(&mut self, state: &mut QueueState) {
        let before = state.errored.len();
        let empty = |queue| self.queue_ring(queue).is_ok_and(|r| r.rptr == r.wptr);
        state.errored.retain(|e| !empty(e.queue));
        let restarted = before - state.errored.len();
        self.said.push(format!(
            "the driver restarted {restarted} of the {before} failed queues"
        ));
    }

    /// What the driver wrote to the word of a stop in stages: `true` when the
    /// stop is over.
    fn next_stage(&mut self, state: &mut QueueState, word: u64) -> bool {
        let at = self.fw_status + word;
        let requested = self.fw_status + self.table.halt_words.requested;
        let told = match self.vm.read_u32(at) {
            Ok(stage::GO_ON) => {
                self.drop_restarted(state);
                self.vm.write_u32(at, stage::STOPPED_AGAIN)
            }
            Ok(stage::RUNS) => {
                state.requested_halt = false;
                self.said
                    .push("the firmware runs again after the driver's recovery".into());
                self.vm.write_u32(requested, 0)
            }
            Ok(_) => Ok(()),
            Err(f) => Err(f),
        };
        if let Err(f) = told {
            self.note(format!("the firmware status does not map: {f}"));
        }
        !state.requested_halt
    }

    /// Whether the driver set `resume`: the firmware takes it and clears
    /// `halted`. An interface without that word has no halt on a job.
    fn driver_resumes(&mut self) -> bool {
        let Some(JobHalt { halted, resume }) = self.table.halt_words.job else {
            return false;
        };
        let base = self.fw_status;
        match self.vm.read_u32(base + resume) {
            Ok(0) => return false,
            Ok(_) => {}
            Err(f) => {
                self.note(format!("the firmware status does not map: {f}"));
                return false;
            }
        }
        let cleared = self
            .vm
            .write_u32(base + resume, 0)
            .and_then(|()| self.vm.write_u32(base + halted, 0));
        if let Err(f) = cleared {
            self.note(format!("the firmware status does not map: {f}"));
        }
        true
    }

    /// A failed job's stamps get their values, and its slot fires: the
    /// driver completes it with the error it marked.
    fn retire_now(&mut self, retire: Retire, value: u32, fired: &mut [u32; 4]) {
        let mut writes = vec![(retire.stamp, value)];
        if let Some((stamp, fw_value)) = retire.fw_stamp {
            writes.push((stamp, fw_value));
        }
        for (stamp, value) in writes {
            if let Err(f) = self.vm.write_u32(stamp, value) {
                self.note(format!("a stamp at {stamp:#x}: {f}"));
            }
        }
        fired[retire.slot as usize / 32] |= 1 << (retire.slot % 32);
    }

    /// A refused job: `ChannelError`, and its queue waits.
    fn channel_error(
        &mut self,
        state: &mut QueueState,
        queue: &Queue,
        retire: Retire,
        why: String,
    ) {
        // One line for each aborted job, with its reason (GZ11c L6): the
        // warning of `note` comes once for each distinct reason.
        if state.errored.len() >= MAX_QUEUES {
            self.said.push(format!(
                "a job on pipe {} (slot {}) refused with no channel error, {MAX_QUEUES} queues wait already: {why}",
                queue.pipe, retire.slot
            ));
            self.note(why);
            return;
        }
        self.said.push(format!(
            "a channel error on pipe {} (slot {}, value {:#x}): {why}",
            queue.pipe, retire.slot, retire.value
        ));
        self.note(why);
        state.errored.push(Errored {
            queue: queue.info,
            pipe: queue.pipe,
            retire,
        });
        self.push_event(
            state,
            Event::ChannelError {
                pipe: queue.pipe,
                slot: retire.slot,
                value: retire.value,
            },
        );
    }

    /// `RecoverChannel`: the queue that gave `ChannelError` takes its
    /// refused command with the value the driver gives, and runs again.
    pub fn recover_channel(
        &mut self,
        state: &mut QueueState,
        pipe_type: u32,
        queue: u64,
        value: u32,
    ) {
        let Some(at) = state
            .errored
            .iter()
            .position(|e| e.queue == queue && e.pipe == pipe_type)
        else {
            self.note(format!(
                "RecoverChannel of the queue at {queue:#x} of pipe {pipe_type}, which gave no error"
            ));
            return;
        };
        let errored = state.errored.remove(at);
        self.retire_now(errored.retire, value, &mut state.fired);
        let skipped = self
            .queue_ring(queue)
            .and_then(|ring| self.advance(ring.state, (ring.rptr + 1) % ring.size));
        if let Err(why) = skipped {
            self.note(why);
        }
        self.said.push(format!(
            "RecoverChannel: the queue of pipe {pipe_type} at {queue:#x} moves on"
        ));
    }

    /// Whether the job in the air is of `context`, or stands before a job of
    /// it.
    pub fn works_for(&self, state: &QueueState, context: u64) -> bool {
        self.flight.as_ref().is_some_and(|flight| {
            let mut queues = std::iter::once(&flight.queue).chain(&state.queues);
            queues.any(|queue| self.of_context(queue.info, context))
        })
    }

    fn of_context(&self, info: u64, context: u64) -> bool {
        self.context_of(info) == Some(context)
    }

    /// The `GpuContextData` that the queue at `info` names.
    fn context_of(&self, info: u64) -> Option<u64> {
        self.vm.read_u64(info + self.table.jobs.gpu_context).ok()
    }

    /// `DestroyContext`: the translations go, and so do the queues of the
    /// context it names, the streams of its vertex jobs and the barriers that
    /// its queues went past (none for a cache flush). No job of that context is in
    /// the air ([`Self::works_for`]). The translations of a job of another
    /// one stay until its end, as the next job drops them.
    pub fn destroy_context(&mut self, state: &mut QueueState, gpu_context: Option<u64>) {
        if let Some(hardware) = self.hardware.as_mut() {
            hardware.users.clear();
        }
        let Some(context) = gpu_context else {
            return;
        };
        let before = state.queues.len() + state.errored.len();
        state.queues.retain(|q| !self.of_context(q.info, context));
        state.errored.retain(|e| !self.of_context(e.queue, context));
        let dropped = before - state.queues.len() - state.errored.len();
        if dropped > 0 {
            self.said.push(format!(
                "DestroyContext of {context:#x}: {dropped} of its queues go"
            ));
        }
        // By the owner that each entry keeps: its queue may be freed by now.
        state.streams.retain(|s| s.context != Some(context));
        state.passed.retain(|p| p.context != Some(context));
        state.put_back.retain(|p| p.stream.context != Some(context));
        let queues = &state.queues;
        state
            .builds
            .retain(|(info, _)| queues.iter().any(|q| q.info == *info));
    }

    /// The fired slots in one `Flag`, then the events that wait, as the
    /// event channel has room: `true` when one was written, and the driver
    /// is to be told.
    pub fn send_events(&mut self, ring: &Ring, state: &mut QueueState) -> bool {
        if state.fired == [0; 4] && state.events.is_empty() {
            return false;
        }
        // The driver moves the read pointer, the firmware the write
        // pointer.
        let Some((rptr, mut wptr)) = self.pointers("the event channel", ring, 0x20) else {
            return false;
        };
        let mut sent = false;
        loop {
            let size = self.table.event_size;
            let mut msg = vec![0u8; size as usize];
            let mut put = |offset: u64, value: u32| {
                msg[offset as usize..offset as usize + 4].copy_from_slice(&value.to_le_bytes())
            };
            let flag = state.fired != [0; 4];
            if flag {
                put(0, event_msg::FLAG);
                for (n, word) in state.fired.iter().enumerate() {
                    put(event_msg::FIRING + 4 * n as u64, *word);
                }
            } else {
                match state.events.first() {
                    None => break,
                    Some(Event::Fault) => put(0, event_msg::FAULT),
                    Some(Event::Timeout { counter, slot }) => {
                        put(0, event_msg::TIMEOUT);
                        put(event_msg::TIMEOUT_COUNTER, *counter);
                        put(event_msg::TIMEOUT_SLOT, *slot);
                    }
                    Some(Event::ChannelError { pipe, slot, value }) => {
                        put(0, self.table.channel_error);
                        put(event_msg::ERROR_TYPE, self.table.aborted);
                        put(event_msg::ERROR_PIPE, *pipe);
                        put(event_msg::ERROR_SLOT, *slot);
                        put(event_msg::ERROR_VALUE, *value);
                    }
                }
            }
            let next = (wptr + 1) % ring.count;
            if next == rptr {
                // Full: the rest waits for the driver to read.
                break;
            }
            let at = ring.ring + u64::from(wptr) * size;
            let written = self
                .vm
                .write(at, &msg)
                .and_then(|()| self.vm.write_u32(ring.state + 0x20, next));
            if let Err(f) = written {
                self.note(format!("the event channel does not map: {f}"));
                break;
            }
            wptr = next;
            sent = true;
            if flag {
                state.fired = [0; 4];
            } else {
                state.events.remove(0);
            }
        }
        sent
    }

    /// The firmware control channel: each message is a flush request of a
    /// handoff slot, done by dropping the cached translations of its range
    /// and saying so in the slot's state. It is answered at once: the driver
    /// of macOS waits a fraction of a second for it and panics after that, and
    /// a job can take longer. The job in the air keeps its translations, and the next one
    /// starts with none.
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
        if (slot as usize) < super::uat::CONTEXTS
            && let Some(hardware) = self.hardware.as_mut()
        {
            hardware.users.flush(slot, start, size);
        }
        handoff.flush_done(slot);
    }
}
