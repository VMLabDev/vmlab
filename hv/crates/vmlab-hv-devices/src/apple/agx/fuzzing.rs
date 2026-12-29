//! The driver's side of a render job, as a script over guest memory, and
//! the body of the fuzz target `apple_agx` (phase asahi GS1, card GZ3,
//! GR8). [`Scene`] lays out what the Asahi driver hands the firmware for one
//! render job, in the order and with the values of `queue/render.rs`,
//! `workqueue.rs` and `queue/mod.rs`: the kernel's half of the UAT, the
//! init data and its rings, the event manager's stamps, a vertex and a
//! fragment work queue, `InitBuffer` and `RunVertex` on the first, a
//! `Barrier` on the vertex stamp and `RunFragment` on the second, each run
//! command with its microsequence, and one user context with the job's
//! control stream and attachment. The tests of `agx` drive it through the
//! ASC, and [`one`] drives the readers of the init data and of the job path
//! with an input's bytes written over it.
//!
//! `fuzz/fuzz_targets/apple_agx.rs` calls [`one`] through the crate, which
//! cargo-fuzz builds with `--cfg fuzzing`; the tests run it for a fixed number
//! of iterations over a seeded mutator, so the merge bar fuzzes the readers
//! too, with no wall-clock limit. The jobs of 27.3.1 are in `fuzzing_27.rs`.

use vm_memory::{Bytes, GuestAddress};

use super::background;
use super::fuzzing_27;
use super::initdata::{self, device_control, runtime};
use super::queue::{self, Engine, NullRenderer, QueueState, layout, op, pipe};
use super::target::{self, Format, Layout, Target};
use super::thread::Hardware;
use super::uat::{self, KernelVm, UserVm};
use crate::GuestMemory;

pub const RAM: u64 = 0x8_0000_0000;
pub const RAM_BYTES: usize = 64 << 20;
/// `gfx-handoff`, `gfx-shared-region` and `gpu-region`.
pub const HANDOFF: u64 = RAM + 0x10_0000;
pub const PAGETABLES: u64 = RAM + 0x10_4000;
pub const TTBS: u64 = RAM + 0x10_8000;
/// The kernel's tables below the top one.
pub const L1: u64 = RAM + 0x11_0000;
pub const L0: u64 = RAM + 0x11_4000;
/// The user context's three tables.
pub const USER_L2: u64 = RAM + 0x11_8000;
pub const USER_L1: u64 = RAM + 0x11_c000;
pub const USER_L0: u64 = RAM + 0x12_0000;
/// The kernel VAs, mapped page by page onto `BACKING`.
pub const KVA: u64 = 0xffff_ffa0_0000_0000;
pub const BACKING: u64 = RAM + 0x20_0000;
pub const PAGES: u64 = 64;
/// The user context of the job, and its pages.
pub const VM_SLOT: u32 = 1;
pub const UVA: u64 = 0x1_0000_0000;
pub const USER_BACKING: u64 = RAM + 0x40_0000;
pub const USER_PAGES: u64 = 8;

// The init data and its rings, as the tests of GZ2 place them.
pub const INIT: u64 = KVA;
pub const RUNTIME: u64 = KVA + 0x4000;
pub const GLOBALS: u64 = KVA + 0x8000;
pub const FW_STATUS: u64 = KVA + 0xc000;
pub const STATES: u64 = KVA + 0x1_0000;
pub const RINGS: u64 = KVA + 0x2_0000;
/// The rings in the order of the init data: the twelve pipes, device
/// control, events, the firmware log, the trace, the statistics, and
/// the firmware control channel of the firmware status.
pub const RING_FIELDS: usize = runtime::PIPE_SETS * runtime::PIPES_PER_SET + 6;
pub const DEVICE_CONTROL: usize = runtime::PIPE_SETS * runtime::PIPES_PER_SET;
pub const EVENT: usize = DEVICE_CONTROL + 1;
pub const FWCTL: usize = DEVICE_CONTROL + 5;

// The render job, past the RTKit buffers of the tests at 0xc_0000.
pub const STAMPS: u64 = KVA + 0xd_0000;
pub const FW_STAMPS: u64 = KVA + 0xd_0200;
pub const VTX_INFO: u64 = KVA + 0xd_0400;
pub const FRAG_INFO: u64 = KVA + 0xd_0500;
pub const VTX_RING_STATE: u64 = KVA + 0xd_0600;
pub const FRAG_RING_STATE: u64 = KVA + 0xd_0680;
pub const VTX_RING: u64 = KVA + 0xd_0800;
pub const FRAG_RING: u64 = KVA + 0xd_0a00;
/// The kernel's `RenderTimestamps` and the user's timestamp buffer, as
/// the driver maps it into the kernel's half.
pub const TIMESTAMPS: u64 = KVA + 0xd_0c00;
pub const USER_TIMESTAMPS: u64 = KVA + 0xd_0c40;
pub const INIT_BUFFER: u64 = KVA + 0xd_1000;
pub const BARRIER: u64 = KVA + 0xd_1100;
pub const VTX_MICROSEQ: u64 = KVA + 0xd_1200;
pub const FRAG_MICROSEQ: u64 = KVA + 0xd_1600;
pub const RUN_VERTEX: u64 = KVA + 0xd_2000;
pub const RUN_FRAGMENT: u64 = KVA + 0xd_3000;
/// The ring of each work queue.
pub const QUEUE_RING: u32 = 64;
/// The event slots of the two queues, and the driver's values of their
/// stamps after this job: `slot << 24` at the start (`EventManager::new`),
/// one step of 0x100 for the job.
pub const VTX_SLOT: u32 = 3;
pub const FRAG_SLOT: u32 = 4;
pub const VTX_VALUE: u32 = (VTX_SLOT << 24) + 0x100;
pub const FRAG_VALUE: u32 = (FRAG_SLOT << 24) + 0x100;
/// The job's control stream and its one attachment, in the user context.
pub const VDM_STREAM: u64 = UVA;
pub const ATTACHMENT: u64 = UVA + 0x4000;
pub const ATTACHMENT_SIZE: u32 = 0x4000;
/// The priority whose pipes the job is kicked on: `run_job` rings
/// `pipe_type | priority << 2`.
pub const PRIORITY: u64 = 2;

/// The state of the `n`th ring, and its messages.
pub fn ring_state(n: usize) -> u64 {
    STATES + n as u64 * 0x40
}

pub fn ring_messages(n: usize) -> u64 {
    RINGS + n as u64 * 0x8000
}

/// The index among the rings of the pipe channel `pipe_type` of
/// priority `set`.
pub fn pipe_ring(pipe_type: u32, set: u64) -> usize {
    set as usize * runtime::PIPES_PER_SET + pipe_type as usize
}

/// The doorbell of the pipe channel `pipe_type` of [`PRIORITY`].
pub fn pipe_doorbell(pipe_type: u32) -> u64 {
    u64::from(pipe_type) | PRIORITY << 2
}

pub fn phys(kva: u64) -> u64 {
    BACKING + (kva - KVA)
}

pub fn user_phys(va: u64) -> u64 {
    USER_BACKING + (va - UVA)
}

/// A render job's memory, as the driver leaves it.
pub struct Scene {
    pub memory: GuestMemory,
}

impl Default for Scene {
    fn default() -> Self {
        Self::new()
    }
}

impl Scene {
    /// RAM with nothing in it.
    pub fn empty() -> Self {
        Self {
            memory: GuestMemory::from_ranges(&[(GuestAddress(RAM), RAM_BYTES)]).unwrap(),
        }
    }

    /// RAM with the kernel's half, the init data, the user context and the
    /// render job, none of it kicked yet.
    pub fn new() -> Self {
        Self::with_memory(Self::empty().memory)
    }

    /// The same, in `memory`, which holds [`RAM_BYTES`] at [`RAM`]: a
    /// memfd for the tests of the import (GZ5).
    pub fn with_memory(memory: GuestMemory) -> Self {
        let scene = Self { memory };
        scene.map_kernel();
        scene.write_init_data(initdata::VER_INFO);
        scene.map_user();
        scene.write_render_job();
        scene
    }

    fn entry(&self, at: u64, value: u64) {
        self.memory.write_obj(value, GuestAddress(at)).unwrap();
    }

    pub fn kwrite(&self, kva: u64, bytes: &[u8]) {
        self.memory
            .write_slice(bytes, GuestAddress(phys(kva)))
            .unwrap();
    }

    pub fn kwrite32(&self, kva: u64, value: u32) {
        self.kwrite(kva, &value.to_le_bytes());
    }

    pub fn kwrite64(&self, kva: u64, value: u64) {
        self.kwrite(kva, &value.to_le_bytes());
    }

    pub fn kread32(&self, kva: u64) -> u32 {
        self.memory.read_obj(GuestAddress(phys(kva))).unwrap()
    }

    pub fn kread64(&self, kva: u64) -> u64 {
        self.memory.read_obj(GuestAddress(phys(kva))).unwrap()
    }

    /// The driver's `Uat::new`: context 0 with the upper half at
    /// `uat-pagetables`, and the kernel's pages below it.
    pub fn map_kernel(&self) {
        self.entry(TTBS + 8, PAGETABLES | 1);
        self.entry(PAGETABLES + 2 * 8, L1 | 3);
        self.entry(L1, L0 | 3);
        for page in 0..PAGES {
            self.entry(L0 + page * 8, (BACKING + page * uat::PAGE) | 3 | (1 << 10));
        }
    }

    /// A user context in slot [`VM_SLOT`], its first table base with its
    /// ASID as `VmInner::ttb` and `bind` write it, and its pages.
    pub fn map_user(&self) {
        self.entry(
            TTBS + u64::from(VM_SLOT) * 16,
            USER_L2 | 1 | (u64::from(VM_SLOT) << 48),
        );
        let index = |va: u64, level: u32| (va >> (14 + 11 * level)) & 0x7ff;
        self.entry(USER_L2 + index(UVA, 2) * 8, USER_L1 | 3);
        self.entry(USER_L1 + index(UVA, 1) * 8, USER_L0 | 3);
        for page in 0..USER_PAGES {
            self.entry(
                USER_L0 + (index(UVA, 0) + page) * 8,
                (USER_BACKING + page * uat::PAGE) | 3 | (1 << 10),
            );
        }
    }

    /// The driver's `make_initdata` and the channels of `GpuManager::new`.
    pub fn write_init_data(&self, ver: [u16; 4]) {
        let mut init = vec![0u8; 0xc0];
        for (n, word) in ver.iter().enumerate() {
            init[2 * n..2 * n + 2].copy_from_slice(&word.to_le_bytes());
        }
        init[0x18..0x20].copy_from_slice(&RUNTIME.to_le_bytes());
        init[0x20..0x28].copy_from_slice(&GLOBALS.to_le_bytes());
        init[0x28..0x30].copy_from_slice(&FW_STATUS.to_le_bytes());
        init[0x30..0x32].copy_from_slice(&0x4000u16.to_le_bytes());
        init[0x32] = 14;
        init[0x33] = 3;
        self.kwrite(INIT, &init);
        let ring = |n: usize| {
            let mut bytes = ring_state(n).to_le_bytes().to_vec();
            bytes.extend_from_slice(&ring_messages(n).to_le_bytes());
            bytes
        };
        let mut rp = vec![0u8; 0x300];
        for n in 0..RING_FIELDS - 1 {
            let at = n * initdata::RING as usize;
            rp[at..at + 16].copy_from_slice(&ring(n));
        }
        let gpu_addr = runtime::BUFFER_MGR_CTL_GPU_ADDR as usize;
        rp[gpu_addr..gpu_addr + 8].copy_from_slice(&0x1234_0000u64.to_le_bytes());
        rp[gpu_addr + 8..gpu_addr + 16].copy_from_slice(&(KVA + 0xd_0000).to_le_bytes());
        self.kwrite(RUNTIME, &rp);
        self.kwrite(FW_STATUS, &ring(RING_FIELDS - 1));
    }

    /// The init data as the firmware reads it.
    pub fn init_data(&self) -> Result<initdata::InitData, initdata::Refusal> {
        initdata::read(
            &KernelVm::new(self.memory.clone(), TTBS),
            INIT,
            initdata::Version::V13_5,
        )
    }

    /// `TxChannel::put` of the driver on the device control channel.
    pub fn put_device_control(&self, kind: u32) -> u32 {
        let mut msg = vec![0u8; device_control::SIZE as usize];
        msg[..4].copy_from_slice(&kind.to_le_bytes());
        self.put(DEVICE_CONTROL, &msg, device_control::COUNT, 0x20)
    }

    /// `TxChannel::put` on ring `n`, whose state has its write pointer at
    /// `wptr_at`: the message, then the write pointer moves on.
    pub fn put(&self, n: usize, msg: &[u8], count: u32, wptr_at: u64) -> u32 {
        let st = ring_state(n);
        let wptr = self.kread32(st + wptr_at);
        self.kwrite(ring_messages(n) + u64::from(wptr) * msg.len() as u64, msg);
        let next = (wptr + 1) % count;
        self.kwrite32(st + wptr_at, next);
        next
    }

    /// `JobSubmission::run`: the pipe message that names the queue at
    /// `info`, on the channel of its type at [`PRIORITY`]. The doorbell.
    pub fn kick(&self, pipe_type: u32, info: u64, wptr: u32, event_slot: u32) -> u64 {
        self.kick_at(PRIORITY, pipe_type, info, wptr, event_slot);
        pipe_doorbell(pipe_type)
    }

    /// [`Self::kick`]'s message on the channel of its type at `priority`.
    pub fn kick_at(&self, priority: u64, pipe_type: u32, info: u64, wptr: u32, event_slot: u32) {
        let mut msg = [0u8; queue::pipe::SIZE as usize];
        msg[0..4].copy_from_slice(&pipe_type.to_le_bytes());
        msg[4..12].copy_from_slice(&info.to_le_bytes());
        msg[12..16].copy_from_slice(&wptr.to_le_bytes());
        msg[16..20].copy_from_slice(&event_slot.to_le_bytes());
        msg[20] = 1;
        self.put(
            pipe_ring(pipe_type, priority),
            &msg,
            initdata::PIPE_COUNT,
            0x20,
        );
    }

    /// The driver's `FwCtlMsg` of a flush of `pages` at `va` in handoff
    /// slot `slot`, after `begin_flush`: state 1 with the range.
    pub fn request_flush(&self, slot: u32, va: u64, pages: u16) {
        let at = HANDOFF + uat::handoff::FLUSH + u64::from(slot) * uat::handoff::FLUSH_SIZE;
        self.entry(at, uat::handoff::FLUSH_REQUESTED);
        self.entry(at + 8, va);
        self.entry(at + 16, u64::from(pages) * uat::PAGE);
        let mut msg = [0u8; queue::fwctl::SIZE as usize];
        msg[0..8].copy_from_slice(&va.to_le_bytes());
        msg[12..16].copy_from_slice(&slot.to_le_bytes());
        msg[16..18].copy_from_slice(&pages.to_le_bytes());
        msg[18..20].copy_from_slice(&2u16.to_le_bytes());
        self.put(FWCTL, &msg, initdata::FWCTL_COUNT, 0x10);
    }

    /// The flush slot's state.
    pub fn flush_state(&self, slot: u32) -> u64 {
        let at = HANDOFF + uat::handoff::FLUSH + u64::from(slot) * uat::handoff::FLUSH_SIZE;
        self.memory.read_obj(GuestAddress(at)).unwrap()
    }

    /// The render job of `submit_render`, queued and not kicked: the event
    /// manager's stamps, the two work queues, and the four commands with
    /// their microsequences.
    pub fn write_render_job(&self) {
        // EventManager::new: each stamp starts at its slot in bits 31:24.
        for slot in 0..queue::STAMP_SLOTS {
            self.kwrite32(STAMPS + 4 * u64::from(slot), slot << 24);
            self.kwrite32(FW_STAMPS + 4 * u64::from(slot), 0);
        }
        // WorkQueue::new.
        for (info, ring_state, ring) in [
            (VTX_INFO, VTX_RING_STATE, VTX_RING),
            (FRAG_INFO, FRAG_RING_STATE, FRAG_RING),
        ] {
            self.kwrite(
                ring_state,
                &[0; queue::queue_info::RING_STATE_SIZE as usize],
            );
            self.kwrite32(ring_state + queue::queue_info::RB_SIZE, QUEUE_RING);
            self.kwrite64(info + queue::queue_info::STATE, ring_state);
            self.kwrite64(info + queue::queue_info::RING, ring);
        }
        // The vertex job's VDM stream: the terminate alone, a render with no
        // draw, as for a clear (GZ7c walks it at the fragment job).
        let mut terminate = [0u8; 32];
        terminate[3] = 0xc0;
        self.memory
            .write_slice(&terminate, GuestAddress(user_phys(VDM_STREAM)))
            .unwrap();
        // The vertex job: InitBuffer, then RunVertex.
        self.kwrite(INIT_BUFFER, &[0; layout::init_buffer::SIZE as usize]);
        self.kwrite32(INIT_BUFFER, queue::command::INIT_BUFFER);
        self.kwrite32(INIT_BUFFER + 0x1c, VTX_VALUE);
        self.write_run_vertex();
        // The fragment job: the Barrier on the vertex job's firmware stamp,
        // then RunFragment.
        let mut barrier = [0u8; layout::barrier::SIZE as usize];
        barrier[0..4].copy_from_slice(&queue::command::BARRIER.to_le_bytes());
        barrier[4..12].copy_from_slice(&(FW_STAMPS + 4 * u64::from(VTX_SLOT)).to_le_bytes());
        barrier[12..16].copy_from_slice(&VTX_VALUE.to_le_bytes());
        barrier[16..20].copy_from_slice(&VTX_SLOT.to_le_bytes());
        barrier[20..24].copy_from_slice(&FRAG_VALUE.to_le_bytes());
        self.kwrite(BARRIER, &barrier);
        self.write_run_fragment();
        // Job::submit: the command pointers in the rings, the write
        // pointers.
        self.kwrite64(VTX_RING, INIT_BUFFER);
        self.kwrite64(VTX_RING + 8, RUN_VERTEX);
        self.kwrite64(FRAG_RING, BARRIER);
        self.kwrite64(FRAG_RING + 8, RUN_FRAGMENT);
        self.kwrite32(VTX_RING_STATE + queue::queue_info::CPU_WPTR, 2);
        self.kwrite32(FRAG_RING_STATE + queue::queue_info::CPU_WPTR, 2);
    }

    fn meta(&self, at: u64, slot: u32, value: u32) {
        use layout::meta::*;
        self.kwrite64(at + STAMP, STAMPS + 4 * u64::from(slot));
        self.kwrite64(at + FW_STAMP, FW_STAMPS + 4 * u64::from(slot));
        self.kwrite32(at + STAMP_VALUE, value);
        self.kwrite32(at + STAMP_SLOT, slot);
    }

    fn write_run_vertex(&self) {
        use layout::vertex::*;
        self.kwrite(RUN_VERTEX, &vec![0u8; SIZE as usize]);
        self.kwrite32(RUN_VERTEX, queue::command::RUN_VERTEX);
        self.kwrite32(RUN_VERTEX + VM_SLOT, self::VM_SLOT);
        self.kwrite64(RUN_VERTEX + JOB_PARAMS1 + VDM_CTRL_STREAM_BASE, VDM_STREAM);
        self.meta(RUN_VERTEX + META, VTX_SLOT, VTX_VALUE);
        // StartVertex, WaitForIdle(vertex), FinalizeVertex, RetireStamp.
        let mut ops = vec![0u8; 0x18c];
        ops[0..4].copy_from_slice(&op::START_VERTEX.to_le_bytes());
        ops[0xc..0x14].copy_from_slice(&(RUN_VERTEX + JOB_PARAMS1).to_le_bytes());
        ops[0x34..0x38].copy_from_slice(&self::VM_SLOT.to_le_bytes());
        ops.extend_from_slice(&(op::WAIT_FOR_IDLE | 1 << 8).to_le_bytes());
        let mut finalize = vec![0u8; 0x84];
        finalize[0..4].copy_from_slice(&op::FINALIZE_VERTEX.to_le_bytes());
        finalize[0x3c..0x44].copy_from_slice(&(FW_STAMPS + 4 * u64::from(VTX_SLOT)).to_le_bytes());
        finalize[0x44..0x48].copy_from_slice(&VTX_VALUE.to_le_bytes());
        ops.extend_from_slice(&finalize);
        ops.extend_from_slice(&(op::RETIRE_STAMP | 0x4000_0000).to_le_bytes());
        self.kwrite(VTX_MICROSEQ, &ops);
        self.kwrite64(RUN_VERTEX + MICROSEQUENCE, VTX_MICROSEQ);
        self.kwrite32(RUN_VERTEX + MICROSEQUENCE_SIZE, ops.len() as u32);
    }

    /// A compute job in place of the vertex job, alone in its queue and with
    /// its stamps: `RunCompute` with StartCompute, FinalizeCompute and
    /// RetireStamp. Kick it with a write pointer of 1.
    pub fn compute_for_vertex(&self) {
        use layout::compute::*;
        self.kwrite(RUN_VERTEX, &vec![0u8; layout::vertex::SIZE as usize]);
        self.kwrite32(RUN_VERTEX, queue::command::RUN_COMPUTE);
        self.kwrite32(RUN_VERTEX + VM_SLOT, self::VM_SLOT);
        self.meta(RUN_VERTEX + META, VTX_SLOT, VTX_VALUE);
        let mut ops = vec![0u8; op::size(op::START_COMPUTE).unwrap() as usize];
        ops[0..4].copy_from_slice(&op::START_COMPUTE.to_le_bytes());
        let at = op::start_compute::JOB_PARAMS1 as usize;
        ops[at..at + 8].copy_from_slice(&(RUN_VERTEX + JOB_PARAMS1).to_le_bytes());
        let at = op::start_compute::VM_SLOT as usize;
        ops[at..at + 4].copy_from_slice(&self::VM_SLOT.to_le_bytes());
        let mut finalize = vec![0u8; op::size(op::FINALIZE_COMPUTE).unwrap() as usize];
        finalize[0..4].copy_from_slice(&op::FINALIZE_COMPUTE.to_le_bytes());
        let at = op::finalize_compute::FW_STAMP as usize;
        let stamp = FW_STAMPS + 4 * u64::from(VTX_SLOT);
        finalize[at..at + 8].copy_from_slice(&stamp.to_le_bytes());
        let at = op::finalize_compute::STAMP_VALUE as usize;
        finalize[at..at + 4].copy_from_slice(&VTX_VALUE.to_le_bytes());
        ops.extend_from_slice(&finalize);
        ops.extend_from_slice(&(op::RETIRE_STAMP | 0x4000_0000).to_le_bytes());
        self.kwrite(VTX_MICROSEQ, &ops);
        self.kwrite64(RUN_VERTEX + MICROSEQUENCE, VTX_MICROSEQ);
        self.kwrite32(RUN_VERTEX + MICROSEQUENCE_SIZE, ops.len() as u32);
        self.kwrite64(VTX_RING, RUN_VERTEX);
        self.kwrite32(VTX_RING_STATE + queue::queue_info::CPU_WPTR, 1);
    }

    fn timestamp_op(start: bool) -> Vec<u8> {
        let mut ts = vec![0u8; 0x3c];
        let header = op::TIMESTAMP | if start { op::timestamp::START } else { 0 };
        ts[0..4].copy_from_slice(&header.to_le_bytes());
        ts[4..12].copy_from_slice(&(RUN_FRAGMENT + 0x918).to_le_bytes());
        ts[0xc..0x14].copy_from_slice(&(RUN_FRAGMENT + 0x920).to_le_bytes());
        let update = RUN_FRAGMENT + if start { 0x920 } else { 0x928 };
        ts[0x14..0x1c].copy_from_slice(&update.to_le_bytes());
        ts[0x1c..0x24].copy_from_slice(&FRAG_INFO.to_le_bytes());
        ts[0x24..0x2c].copy_from_slice(&(RUN_FRAGMENT + 0x930).to_le_bytes());
        ts
    }

    fn write_run_fragment(&self) {
        use layout::fragment::*;
        self.kwrite(RUN_FRAGMENT, &vec![0u8; SIZE as usize]);
        self.kwrite32(RUN_FRAGMENT, queue::command::RUN_FRAGMENT);
        self.kwrite32(RUN_FRAGMENT + VM_SLOT, self::VM_SLOT);
        self.meta(RUN_FRAGMENT + META, FRAG_SLOT, FRAG_VALUE);
        // The timestamp pointers: the kernel's fragment start and end of
        // `RenderTimestamps`, and the user's buffer.
        self.kwrite64(RUN_FRAGMENT + 0x920, TIMESTAMPS + 0x10);
        self.kwrite64(RUN_FRAGMENT + 0x928, TIMESTAMPS + 0x18);
        self.kwrite64(RUN_FRAGMENT + 0x930, USER_TIMESTAMPS);
        self.kwrite64(RUN_FRAGMENT + 0x938, USER_TIMESTAMPS + 8);
        // StartFragment, Timestamp(start), WaitForIdle(fragment),
        // Timestamp(end), FinalizeFragment, RetireStamp.
        let mut ops = vec![0u8; 0x1ac];
        ops[0..4].copy_from_slice(&op::START_FRAGMENT.to_le_bytes());
        ops[4..12].copy_from_slice(&(RUN_FRAGMENT + 0x3c8).to_le_bytes());
        ops[0xc..0x14].copy_from_slice(&(RUN_FRAGMENT + JOB_PARAMS1).to_le_bytes());
        ops[0x4c..0x50].copy_from_slice(&self::VM_SLOT.to_le_bytes());
        let list = op::start_fragment::ATTACHMENTS as usize;
        ops[list..list + 8].copy_from_slice(&ATTACHMENT.to_le_bytes());
        ops[list + 8..list + 12].copy_from_slice(&ATTACHMENT_SIZE.to_le_bytes());
        let count = list + op::ATTACHMENTS_COUNT as usize;
        ops[count..count + 4].copy_from_slice(&1u32.to_le_bytes());
        ops.extend_from_slice(&Self::timestamp_op(true));
        ops.extend_from_slice(&(op::WAIT_FOR_IDLE | 1 << 16).to_le_bytes());
        ops.extend_from_slice(&Self::timestamp_op(false));
        let mut finalize = vec![0u8; 0xb4];
        finalize[0..4].copy_from_slice(&op::FINALIZE_FRAGMENT.to_le_bytes());
        finalize[0xc..0x14].copy_from_slice(&(FW_STAMPS + 4 * u64::from(FRAG_SLOT)).to_le_bytes());
        finalize[0x14..0x18].copy_from_slice(&FRAG_VALUE.to_le_bytes());
        ops.extend_from_slice(&finalize);
        ops.extend_from_slice(&(op::RETIRE_STAMP | 0x4000_0000).to_le_bytes());
        self.kwrite(FRAG_MICROSEQ, &ops);
        self.kwrite64(RUN_FRAGMENT + MICROSEQUENCE, FRAG_MICROSEQ);
        self.kwrite32(RUN_FRAGMENT + MICROSEQUENCE_SIZE, ops.len() as u32);
    }
}

/// What may be overwritten by an input: everything the firmware reads,
/// the tables included.
const PATCHED: [(u64, u64); 3] = [
    (TTBS, 0x2_0000),
    (BACKING, PAGES * uat::PAGE),
    (USER_BACKING, USER_PAGES * uat::PAGE),
];

/// The scenes of [`one`], each with its jobs kicked: the render of 13.5, and
/// the render, a compute job and a signal of 27.3.1 (card #3526).
const SCENES: u8 = 4;

/// The scene `pick`, its interface, and the GPU context of its queues.
fn kicked(pick: u8) -> (Scene, initdata::Version, u64) {
    let pick = pick % SCENES;
    if pick == 0 {
        let scene = Scene::new();
        scene.kick(pipe::VERTEX, VTX_INFO, 2, VTX_SLOT);
        scene.kick(pipe::FRAGMENT, FRAG_INFO, 2, FRAG_SLOT);
        return (scene, initdata::Version::V13_5, 0);
    }
    let scene = fuzzing_27::scene();
    let mut first = pipe::VERTEX;
    if pick == 2 {
        fuzzing_27::compute_for_vertex(&scene, 0);
        first = pipe::COMPUTE;
    }
    if pick == 3 {
        fuzzing_27::signal_for_fragment(&scene, false);
    }
    fuzzing_27::kick(&scene, first, VTX_INFO, VTX_SLOT);
    fuzzing_27::kick(&scene, pipe::FRAGMENT, FRAG_INFO, FRAG_SLOT);
    let context = fuzzing_27::GPU_CONTEXT;
    (scene, initdata::Version::V27_3, context)
}

/// Run one input: a list of patches of eight bytes each, a 32-bit offset
/// into the bytes the firmware reads ([`PATCHED`], modulo its length) and
/// a 32-bit value, written over a [`Scene`]; the first byte after the last
/// patch picks the scene ([`kicked`]), none is that of 13.5. Then the firmware
/// reads the init data and takes the job's doorbells, the kick, a flush
/// request and the event channel as the ASC would. It must neither panic nor
/// hang. The jobs that ended, by pipe.
pub fn one(data: &[u8]) -> [u64; 3] {
    let pick = data.as_chunks::<8>().1.first().copied().unwrap_or(0);
    let (scene, version, context) = kicked(pick);
    let total: u64 = PATCHED.iter().map(|(_, len)| len).sum();
    for patch in data.as_chunks::<8>().0 {
        let mut offset = u64::from(u32::from_le_bytes(patch[..4].try_into().unwrap())) % total;
        let value = &patch[4..];
        for (base, len) in PATCHED {
            if offset < len {
                let at = base + offset.min(len - value.len() as u64);
                scene.memory.write_slice(value, GuestAddress(at)).unwrap();
                break;
            }
            offset -= len;
        }
    }
    let vm = KernelVm::new(scene.memory.clone(), TTBS);
    let Ok(init) = initdata::read(&vm, INIT, version) else {
        return [0; 3];
    };
    let mut parts = EngineParts::new(&scene.memory, Box::new(NullRenderer::default()));
    let mut engine = parts.engine(&vm, &init);
    let mut state = QueueState::default();
    for which in 0..0x10 {
        engine.pipe_doorbell(&init.pipes, &mut state, which);
        engine.run(&mut state);
        assert!(state.queues.len() <= queue::MAX_QUEUES);
    }
    // The interface of 27.3.1 has no such channel.
    if version.table().fwctl_doorbell.is_some() {
        engine.fwctl(&init.fwctl);
    }
    engine.run(&mut state);
    let _ = engine.send_events(&init.event, &mut state);
    // The error conversation (card GZ4): the driver's answers, whatever
    // the queues came to.
    if version.table().halt_words.job.is_some() {
        let resume = init.fw_status + initdata::fw_status::RESUME;
        let _ = engine.vm.write_u32(resume, 1);
    }
    engine.halt_on_request(&mut state, 0, true);
    engine.halt_on_request(&mut state, u64::MAX, false);
    engine.resume(&mut state);
    engine.wake(&mut state);
    for errored in state.errored.clone() {
        engine.recover_channel(
            &mut state,
            errored.pipe,
            errored.queue,
            errored.retire.value,
        );
    }
    engine.destroy_context(&mut state, Some(context));
    let of_it = |owner: Option<u64>| owner == Some(context);
    assert!(!state.streams.iter().any(|s| of_it(s.context)));
    assert!(!state.passed.iter().any(|p| of_it(p.context)));
    engine.run(&mut state);
    let _ = engine.send_events(&init.event, &mut state);
    assert!(state.errored.len() <= queue::MAX_QUEUES);
    assert!(state.events.len() <= queue::MAX_EVENTS);
    let cached = engine.hardware().users.cached();
    assert!(cached <= uat::CACHED_PAGES);
    engine.jobs
}

/// What an [`Engine`] borrows, for an engine without a firmware around it:
/// each job runs in place, and the clock stands.
pub(super) struct EngineParts {
    pub(super) hardware: Option<Hardware>,
    flight: Option<queue::Flight>,
    next: Option<u64>,
    ran: u64,
    fault_info: std::sync::atomic::AtomicU64,
}

impl EngineParts {
    pub(super) fn new(memory: &GuestMemory, renderer: Box<dyn queue::Renderer>) -> Self {
        let users = UserVm::new(memory.clone(), TTBS);
        Self {
            hardware: Some(Hardware {
                renderer,
                users,
                lost: false,
            }),
            flight: None,
            next: None,
            ran: 0,
            fault_info: std::sync::atomic::AtomicU64::new(0),
        }
    }

    pub(super) fn engine<'a>(
        &'a mut self,
        vm: &'a KernelVm,
        init: &initdata::InitData,
    ) -> Engine<'a> {
        Engine {
            vm,
            hardware: &mut self.hardware,
            thread: None,
            flight: &mut self.flight,
            held: false,
            next: &mut self.next,
            handoff: HANDOFF,
            ran: &mut self.ran,
            clock: &|| 7,
            notes: Vec::new(),
            jobs: [0; 3],
            table: init.version.table(),
            globals: init.globals,
            fw_status: init.fw_status,
            fault_info: &self.fault_info,
            said: Vec::new(),
        }
    }
}

/// The user page of [`shaders`]: the USC word lists, the code and the
/// uniforms of a fragment job's background and end-of-tile programs.
pub const SHADER_PAGE: u64 = UVA + 7 * uat::PAGE;
const BG_WORDS: u64 = 0x000;
const EOT_WORDS: u64 = 0x100;
const UNIFORMS: u64 = 0x200;
const BG_CODE: u64 = 0x400;
const EOT_CODE: u64 = 0x800;
/// The clear of an RGBA8 target and its store, as Mesa's compiler writes
/// them (the corpus of GD5, `vmlab-hv-agx/tests/corpus`).
pub const CLEAR_CODE: [u8; 34] = [
    0x7e, 0x01, 0x84, 0x09, 0x80, 0x00, 0x7e, 0x05, 0x86, 0x09, 0x80, 0x00, 0x7e, 0x09, 0x88, 0x09,
    0x80, 0x00, 0x7e, 0x0d, 0x8a, 0x09, 0x80, 0x00, 0x09, 0x01, 0x00, 0x04, 0xf0, 0xfc, 0x00, 0x03,
    0x88, 0x00,
];
pub const STORE_CODE: [u8; 18] = [
    0x62, 0x01, 0x00, 0x00, 0x00, 0x00, 0xb1, 0x80, 0x00, 0x80, 0x00, 0x4a, 0x00, 0x00, 0x0a, 0x00,
    0x88, 0x00,
];

/// A USC word list naming the code at `code` of [`SHADER_PAGE`].
fn shader_words(first: [u8; 8], code: u64) -> Vec<u8> {
    let mut words = first.to_vec();
    let rel = ((SHADER_PAGE - UVA + code) as u32).to_le_bytes();
    words.extend_from_slice(&[target::usc::SHADER, 0]);
    words.extend_from_slice(&rel);
    words.extend_from_slice(&[target::usc::REGISTERS, 0x01, 0, 0]);
    words.extend_from_slice(&[target::usc::NO_PRESHADER, 0]);
    words
}

/// Card #3483: `main`, the program at the start of `data`, with the functions
/// that it calls from `data` in the place of their calls, or as it is where
/// they are refused. A call through a register may reach those that a direct
/// call names.
fn with_functions(
    data: &[u8],
    main: Vec<vmlab_hv_agx::isa::Instr>,
) -> Vec<vmlab_hv_agx::isa::Instr> {
    use vmlab_hv_agx::{calls, program::RunDecoder};
    let mut functions = calls::Functions::new();
    let mut open = calls::targets(&main, 0).unwrap_or_default();
    while let Some(at) = open.pop() {
        if functions.contains_key(&at) || functions.len() == calls::MAX_FUNCTIONS {
            continue;
        }
        let code = data.get(at as usize..).unwrap_or_default();
        if let Ok(function) = RunDecoder::function().decode(code, "function") {
            open.extend(calls::targets(&function, at).unwrap_or_default());
            functions.insert(at, function);
        }
    }
    let chosen: Vec<u32> = functions.keys().copied().collect();
    calls::place(main.clone(), 0, &functions, &chosen).unwrap_or(main)
}

/// Run one input through the readers of the guest's shader programs (card
/// GZ6, GR8): the USC word list, the decoder of straight code and the
/// translation. The input's first byte picks the render targets, the
/// rest is patches of six bytes, a 16-bit offset into [`SHADER_PAGE`] and
/// a 32-bit value, written over a job whose background program clears an
/// RGBA8 target and whose end-of-tile program stores it; then the
/// background and end-of-tile programs are read and translated as the
/// renderer does before it opens a device. The whole input is also given
/// to each reader as it is. It must neither panic nor hang. True when both
/// programs translate.
pub fn shaders(data: &[u8]) -> bool {
    let _ = target::usc_list(data);
    if let Ok(main) = vmlab_hv_agx::program::decode_run(data, "main") {
        let main = with_functions(data, main);
        let program = vmlab_hv_agx::program::Program {
            preamble: None,
            main,
        };
        for stage in [
            vmlab_hv_agx::translate::Stage::Fragment,
            vmlab_hv_agx::translate::Stage::Compute,
            vmlab_hv_agx::translate::Stage::Vertex,
            vmlab_hv_agx::translate::Stage::Kernel,
        ] {
            let bindings = vmlab_hv_agx::translate::Bindings {
                planes: false,
                textures: vec![(0, vmlab_hv_agx::translate::Class::Float)],
                tile: vec![(0, 0)],
                samples: 1 + u32::from(data.first().copied().unwrap_or(0) & 3),
                varyings: Vec::new(),
                tile_place: None,
                tile_before: Vec::new(),
                uvs_point_size: Some(4),
                uvs_layer: None,
                uvs_clip: None,
                position: Default::default(),
                uvs_outputs: 5,
                uvs_halves: None,
                places: None,
                uvs_varyings: false,
                float_targets: Vec::new(),
                half_targets: Vec::new(),
                packed_float_targets: Vec::new(),
                packed_unorm_targets: Vec::new(),
                sint_targets: Vec::new(),
                target_components: Vec::new(),
                local_size: [8, 4, 1],
                heap_samplers: 0,
                pixel_samplers: Vec::new(),
                nearest: Default::default(),
                cubic: Default::default(),
                bound_samplers: 0,
                images: Vec::new(),
                image_loads: Vec::new(),
                local_bytes: 256,
                address_images: Vec::new(),
                image_words: false,
                computed: if data.get(1).is_some_and(|b| b & 8 != 0) {
                    vmlab_hv_agx::translate::Computed::Probe
                } else {
                    vmlab_hv_agx::translate::Computed::Refused
                },
                missed_keys: false,
                table_classes: Vec::new(),
                computed_pbes: Vec::new(),
                computed_loads: Vec::new(),
                count_steps: data.get(1).is_some_and(|b| b & 1 != 0),
                mark_writes: data.get(1).is_some_and(|b| b & 2 != 0),
                resumes: data.get(1).is_some_and(|b| b & 4 != 0),
                imageblock: None,
                point_coord: Default::default(),
                null_textures: Vec::new(),
                native_halves: data.get(1).is_some_and(|b| b & 16 != 0),
                native_half_fma: data.get(1).is_some_and(|b| b & 32 != 0),
                call_words: data.get(1).is_some_and(|b| b & 32 != 0),
                copies_apart: data.get(1).is_some_and(|b| b & 64 != 0),
                tile_threads: data.get(1).is_some_and(|b| b & 32 != 0),
                quads: true,
                bound_textures: [0, 3]
                    .map(|slot| vmlab_hv_agx::translate::BoundTexture {
                        slot,
                        dim: vmlab_hv_agx::spirv::num::DIM_2D,
                        arrayed: false,
                        ms: false,
                        depth: false,
                    })
                    .to_vec(),
                zs_tests: None,
                uniform_values: Vec::new(),
            };
            let _ = vmlab_hv_agx::translate::translate(&program, stage, &bindings);
        }
    }

    let scene = Scene::new();
    let write = |at: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(user_phys(SHADER_PAGE + at)))
            .unwrap();
    };
    write(
        BG_WORDS,
        &shader_words(
            target::encode_uniform_word(4, 8, SHADER_PAGE + UNIFORMS),
            BG_CODE,
        ),
    );
    write(
        EOT_WORDS,
        &shader_words(target::encode_texture_word(0, 1, SHADER_PAGE), EOT_CODE),
    );
    write(UNIFORMS, &[0x3f; 16]);
    write(BG_CODE, &CLEAR_CODE);
    write(EOT_CODE, &STORE_CODE);
    let (pick, patches) = data.split_first().unwrap_or((&0, &[]));
    for patch in patches.as_chunks::<6>().0 {
        let at = u64::from(u16::from_le_bytes([patch[0], patch[1]])) % (uat::PAGE - 4);
        write(at, &patch[2..]);
    }
    const FORMATS: [Format; 4] = [
        Format::Rgba8Unorm,
        Format::R32Uint,
        Format::Rgba16Float,
        Format::R8Unorm,
    ];
    let targets: Vec<Target> = (0..1 + u32::from(pick >> 6))
        .map(|n| Target {
            index: n * u32::from(1 + (pick & 1)),
            format: FORMATS[usize::from((pick >> (2 * (n % 3))) & 3)],
            layout: Layout::GpuTiled,
            width: 8,
            height: 8,
            address: SHADER_PAGE,
            view: target::View::PLAIN,
        })
        .collect();
    let fragment = queue::Fragment {
        width: 8,
        height: 8,
        usc_base: UVA,
        eot_usc: (SHADER_PAGE - UVA + EOT_WORDS) as u32 | 4,
        bg_usc: (SHADER_PAGE - UVA + BG_WORDS) as u32 | 4,
        zs: Default::default(),
        sampler_heap: 0,
        sampler_count: 0,
        multisamplectl: 0,
        oclqry_base: 0,
        tile_size: None,
        samples: 1,
    };
    let mut users = UserVm::new(scene.memory.clone(), TTBS);
    let mut targets = targets;
    let stores = background::tilebuffer(&mut users, VM_SLOT, &fragment, &mut targets);
    let tile = match &stores {
        Ok(tile) => tile.clone(),
        Err(_) => match target::Tilebuffer::of(&targets) {
            Ok(tile) => tile,
            Err(_) => return false,
        },
    };
    let eot = stores.is_ok()
        && background::end_of_tile(
            &mut users,
            VM_SLOT,
            &fragment,
            &targets,
            &tile,
            &mut Default::default(),
        )
        .is_ok();
    match background::background(
        &mut users,
        VM_SLOT,
        &fragment,
        &targets,
        &tile,
        &mut Default::default(),
    ) {
        Ok(bg) => {
            // The uniform file is 512 halves at most.
            assert!(bg.uniforms.len() <= 1024 + 16);
            // Each output is a target's, or discarded at a number that no
            // target has (F3 of GZ26b).
            assert!(bg.outputs.iter().all(|rt| {
                targets.iter().any(|t| t.index == *rt)
                    || (bg.discarded.iter().any(|(d, _)| d == rt)
                        && targets.iter().all(|t| t.index != *rt))
            }));
            eot
        }
        Err(_) => false,
    }
}

/// A mutator with a seed, for the tests: xorshift.
pub struct Mutator(u64);

impl Mutator {
    pub fn new(seed: u64) -> Self {
        Self(seed | 1)
    }

    pub fn step(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// An input of up to `patches` patches, aimed at the structures the
    /// job path reads more often than at random bytes.
    pub fn input(&mut self, patches: usize) -> Vec<u8> {
        let hot = [
            phys(VTX_RING_STATE) - BACKING + 0x2_0000,
            phys(RUN_VERTEX) - BACKING + 0x2_0000,
            phys(RUN_FRAGMENT) - BACKING + 0x2_0000,
            phys(VTX_MICROSEQ) - BACKING + 0x2_0000,
            phys(FRAG_MICROSEQ) - BACKING + 0x2_0000,
            phys(ring_state(pipe_ring(pipe::FRAGMENT, PRIORITY))) - BACKING + 0x2_0000,
            phys(INIT) - BACKING + 0x2_0000,
        ];
        let count = (self.step() as usize % patches) + 1;
        let mut out = Vec::with_capacity(count * 8);
        for _ in 0..count {
            let pick = self.step();
            let offset = if pick.is_multiple_of(4) {
                pick >> 8
            } else {
                hot[(pick >> 2) as usize % hot.len()] + ((pick >> 16) % 0x600)
            };
            out.extend_from_slice(&(offset as u32).to_le_bytes());
            let value = match self.step() % 4 {
                0 => 0,
                1 => u32::MAX,
                2 => self.step() as u32 % 0x200,
                _ => self.step() as u32,
            };
            out.extend_from_slice(&value.to_le_bytes());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each scene untouched runs its jobs to their end: a vertex and a
    /// fragment job at 13.5 and at 27.3.1, a compute job in place of the vertex
    /// job, whose stamp the fragment job waits for, and a signal, which is a
    /// job of no pipe.
    #[test]
    fn the_scenes_untouched_run_their_jobs() {
        assert_eq!(one(&[]), [1, 1, 0]);
        let ran: Vec<_> = (0..SCENES).map(|pick| one(&[pick])).collect();
        assert_eq!(ran, [[1, 1, 0], [1, 1, 0], [0, 1, 1], [1, 0, 0]]);
    }

    /// The merge bar's fuzzing: a fixed count of mutated inputs, with no
    /// wall-clock limit.
    #[test]
    fn the_job_path_takes_mutated_scenes_without_a_panic() {
        let mut mutator = Mutator::new(0x1711);
        for pick in 0..SCENES {
            for _ in 0..300 {
                let mut input = mutator.input(6);
                input.push(pick);
                one(&input);
            }
        }
    }

    /// The scene of [`shaders`] untouched: its programs read and translate.
    #[test]
    fn the_shader_scene_untouched_translates_its_programs() {
        // One RGBA8 target: the clear and the store of the corpus.
        assert!(shaders(&[0]));
    }

    /// The merge bar's fuzzing of the shader readers (GZ6): a fixed count
    /// of mutated inputs, with no wall-clock limit. Each patch hits the
    /// word lists or the code more often than the rest of the page.
    #[test]
    fn the_shader_readers_take_mutated_programs_without_a_panic() {
        let mut mutator = Mutator::new(0x1738);
        for _ in 0..2000 {
            let mut input = vec![mutator.step() as u8];
            for _ in 0..(mutator.step() % 6) + 1 {
                let pick = mutator.step();
                let at = match pick % 4 {
                    0 => BG_WORDS + (pick >> 8) % 0x20,
                    1 => EOT_WORDS + (pick >> 8) % 0x20,
                    2 => BG_CODE + (pick >> 8) % 0x24,
                    _ => EOT_CODE + (pick >> 8) % 0x14,
                };
                input.extend_from_slice(&(at as u16).to_le_bytes());
                input.extend_from_slice(&(mutator.step() as u32).to_le_bytes());
            }
            shaders(&input);
            // The raw readers on the input's bytes after the first.
            shaders(&input[1..]);
        }
    }
}
