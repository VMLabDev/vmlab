//! The jobs of one interface of the GPU firmware, as a table: where the pipe
//! message, the work queue, the commands and the operations of a microsequence
//! have the fields that the model reads (card #3444). The meaning of a field is
//! the same in each interface, and `queue.rs` has it.

use super::queue::{layout, op, pipe, queue_info};

/// Where the jobs of one interface have their fields.
#[derive(Debug, PartialEq, Eq)]
pub struct Jobs {
    pub message: Message,
    /// The `GpuContextData` in a work queue.
    pub gpu_context: u64,
    /// The value that a barrier waits for.
    pub wait_value: u64,
    /// The run commands by pipe, where the model knows them.
    pub commands: [Option<Command>; 3],
    /// A `RunBlitter` on a fragment queue, where the model knows it (G2561).
    pub blitter: Option<Command>,
    /// The command of a job that gives the hardware nothing and only writes its
    /// stamps, on a queue of any pipe: its type and its fields.
    pub signal: Option<(u32, Command)>,
    /// The command that names the buffer of the tiler again ahead of a vertex
    /// job (G2400), on a vertex queue: its type.
    pub tiler_buffer: Option<u32>,
    pub ops: &'static [Op],
}

/// A message of a pipe channel.
#[derive(Debug, PartialEq, Eq)]
pub struct Message {
    pub size: u64,
    pub work_queue: u64,
    pub pipe_type: u64,
    pub event_slot: u64,
    /// The bytes of the event slot.
    pub event_slot_size: usize,
}

/// A run command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Command {
    pub vm_slot: u64,
    pub microsequence: u64,
    pub microsequence_size: u64,
    pub meta: u64,
    /// The sampler heap and its count, where they are known.
    pub samplers: Option<(u64, u64)>,
}

/// An operation of a microsequence: the low byte of its header, its size and
/// what it does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Op {
    pub code: u32,
    pub size: u64,
    pub does: Does,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Does {
    /// Wait for the pipe of the header.
    Wait,
    /// Hand the job of a pipe to the hardware.
    Start {
        pipe: u32,
        params1: u64,
        vm_slot: u64,
        /// The attachment list, where it is known.
        attachments: Option<u64>,
    },
    /// Hand the pass of a `RunBlitter` to the hardware (G2561). Its fields are
    /// in the command itself.
    StartBlit {
        vm_slot: u64,
    },
    Timestamp,
    /// Write the firmware stamp.
    Finalize {
        fw_stamp: u64,
        stamp_value: u64,
    },
    /// Write the stamp and fire the slot: the end.
    Retire,
}

impl Jobs {
    pub fn op(&self, code: u32) -> Option<Op> {
        self.ops.iter().find(|op| op.code == code).copied()
    }
}

const fn known(code: u32, size: u64, does: Does) -> Op {
    Op { code, size, does }
}

/// G13 at 13.5, from the sources of `queue.rs`.
pub const JOBS_13_5: Jobs = Jobs {
    message: Message {
        size: pipe::SIZE,
        work_queue: pipe::WORK_QUEUE,
        pipe_type: pipe::PIPE_TYPE,
        event_slot: pipe::EVENT_SLOT,
        event_slot_size: 4,
    },
    gpu_context: queue_info::GPU_CONTEXT,
    wait_value: layout::barrier::WAIT_VALUE,
    commands: [
        Some(Command {
            vm_slot: layout::vertex::VM_SLOT,
            microsequence: layout::vertex::MICROSEQUENCE,
            microsequence_size: layout::vertex::MICROSEQUENCE_SIZE,
            meta: layout::vertex::META,
            samplers: Some((layout::vertex::SAMPLER_ARRAY, layout::vertex::SAMPLER_COUNT)),
        }),
        Some(Command {
            vm_slot: layout::fragment::VM_SLOT,
            microsequence: layout::fragment::MICROSEQUENCE,
            microsequence_size: layout::fragment::MICROSEQUENCE_SIZE,
            meta: layout::fragment::META,
            samplers: Some((
                layout::fragment::SAMPLER_ARRAY,
                layout::fragment::SAMPLER_COUNT,
            )),
        }),
        Some(Command {
            vm_slot: layout::compute::VM_SLOT,
            microsequence: layout::compute::MICROSEQUENCE,
            microsequence_size: layout::compute::MICROSEQUENCE_SIZE,
            meta: layout::compute::META,
            samplers: Some((
                layout::compute::SAMPLER_ARRAY,
                layout::compute::SAMPLER_COUNT,
            )),
        }),
    ],
    blitter: Some(Command {
        vm_slot: layout::blitter::VM_SLOT,
        microsequence: layout::blitter::MICROSEQUENCE,
        microsequence_size: layout::blitter::MICROSEQUENCE_SIZE,
        meta: layout::blitter::META,
        samplers: None,
    }),
    signal: None,
    tiler_buffer: None,
    ops: &[
        known(op::WAIT_FOR_IDLE, 4, Does::Wait),
        known(op::WAIT_FOR_IDLE2, 4, Does::Wait),
        known(op::RETIRE_STAMP, 4, Does::Retire),
        known(op::TIMESTAMP, 0x3c, Does::Timestamp),
        known(
            op::START_VERTEX,
            0x18c,
            Does::Start {
                pipe: pipe::VERTEX,
                params1: op::start_vertex::JOB_PARAMS1,
                vm_slot: op::start_vertex::VM_SLOT,
                attachments: Some(op::start_vertex::ATTACHMENTS),
            },
        ),
        known(
            op::FINALIZE_VERTEX,
            0x84,
            Does::Finalize {
                fw_stamp: op::finalize_vertex::FW_STAMP,
                stamp_value: op::finalize_vertex::STAMP_VALUE,
            },
        ),
        known(
            op::START_FRAGMENT,
            0x1ac,
            Does::Start {
                pipe: pipe::FRAGMENT,
                params1: op::start_fragment::JOB_PARAMS1,
                vm_slot: op::start_fragment::VM_SLOT,
                attachments: Some(op::start_fragment::ATTACHMENTS),
            },
        ),
        known(
            op::FINALIZE_FRAGMENT,
            0xb4,
            Does::Finalize {
                fw_stamp: op::finalize_fragment::FW_STAMP,
                stamp_value: op::finalize_fragment::STAMP_VALUE,
            },
        ),
        known(
            op::START_BLIT,
            0x16c,
            Does::StartBlit {
                vm_slot: op::start_blit::VM_SLOT,
            },
        ),
        known(
            op::FINALIZE_BLIT,
            0xf4,
            Does::Finalize {
                fw_stamp: op::finalize_blit::FW_STAMP,
                stamp_value: op::finalize_blit::STAMP_VALUE,
            },
        ),
        known(
            op::START_COMPUTE,
            0x16c,
            Does::Start {
                pipe: pipe::COMPUTE,
                params1: op::start_compute::JOB_PARAMS1,
                vm_slot: op::start_compute::VM_SLOT,
                attachments: Some(op::start_compute::ATTACHMENTS),
            },
        ),
        known(
            op::FINALIZE_COMPUTE,
            0x7c,
            Does::Finalize {
                fw_stamp: op::finalize_compute::FW_STAMP,
                stamp_value: op::finalize_compute::STAMP_VALUE,
            },
        ),
    ],
};

/// G13 at 27.3.1 (G1867). No public source: each value is mark TR, read from
/// the first jobs that Apple's driver writes in our own boots (card #3444),
/// beside those of 13.5. The parameter blocks that the start operations name
/// have the fields of 13.5 at the same places, so they are not here.
///
/// The sampler heap of a kernel is from the job of card #3483: an address of its
/// context with eight samplers after an empty place, then the count 9, as far
/// in front of `meta` as at 13.5. Those of a vertex and of a fragment job are
/// from the render of our own program that takes its samplers from an argument
/// buffer (G2566 and G2567, card #3640): four samplers after an empty place and
/// the count 5, 0x28 in front of `meta` in both. Without them the number of a
/// sampler in a register was taken for a bound slot.
///
/// Not known, and left out: the place of the attachment list of a render (it was
/// empty).
pub const JOBS_27_3: Jobs = Jobs {
    message: Message {
        size: 0x18,
        work_queue: 0x08,
        pipe_type: 0x10,
        event_slot: 0x16,
        event_slot_size: 1,
    },
    gpu_context: 0x7c,
    // A second address of the stamp is in front of it.
    wait_value: 0x14,
    commands: [
        Some(Command {
            vm_slot: 0x0c,
            microsequence: 0x46c,
            microsequence_size: 0x474,
            meta: 0x580,
            samplers: Some((0x558, 0x560)),
        }),
        Some(Command {
            vm_slot: 0x0c,
            microsequence: 0x14,
            microsequence_size: 0x1c,
            meta: 0x8e4,
            samplers: Some((0x8bc, 0x8c4)),
        }),
        Some(Command {
            vm_slot: 0x0c,
            microsequence: 0x1e8,
            microsequence_size: 0x1f0,
            meta: 0x294,
            samplers: Some((0x284, 0x28c)),
        }),
    ],
    // G1972: behind a barrier on the fragment queue of the window server. Its
    // one operation (0x0e) has the firmware's stamp, and an address beside it
    // that the model does not know and leaves alone.
    // The mip command of 27.3.1 is a kernel (#3638).
    blitter: None,
    signal: Some((
        9,
        Command {
            vm_slot: 0x14,
            microsequence: 0x1c,
            microsequence_size: 0x24,
            meta: 0x2c,
            samplers: None,
        },
    )),
    // G2400 (card #3597): its words are the context, the slot and the address of
    // the tiler's buffer, as in the InitBuffer commands of the queue, and the
    // stamp value of the vertex job behind it, which writes that stamp itself.
    // No barrier waited for the command. No public source names the type.
    tiler_buffer: Some(5),
    ops: &[
        known(0, 4, Does::Wait),
        known(2, 4, Does::Retire),
        known(3, 0x4c, Does::Timestamp),
        known(
            5,
            0x19c,
            Does::Start {
                pipe: pipe::VERTEX,
                params1: 0x0c,
                vm_slot: 0x3c,
                attachments: None,
            },
        ),
        known(
            6,
            0x9c,
            Does::Finalize {
                fw_stamp: 0x48,
                stamp_value: 0x50,
            },
        ),
        known(
            7,
            0x1b4,
            Does::Start {
                pipe: pipe::FRAGMENT,
                params1: 0x0c,
                vm_slot: 0x54,
                attachments: None,
            },
        ),
        known(
            8,
            0xbc,
            Does::Finalize {
                fw_stamp: 0x0c,
                stamp_value: 0x14,
            },
        ),
        known(
            0x0b,
            0x16c,
            Does::Start {
                pipe: pipe::COMPUTE,
                params1: 0x0c,
                vm_slot: 0x24,
                attachments: Some(0x50),
            },
        ),
        known(
            0x0c,
            0x84,
            Does::Finalize {
                fw_stamp: 0x2c,
                stamp_value: 0x34,
            },
        ),
        known(
            0x0e,
            0x4c,
            Does::Finalize {
                fw_stamp: 0x30,
                stamp_value: 0x38,
            },
        ),
    ],
};
