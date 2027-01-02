//! The GPU of the Apple M1 (AGX, the G13G of T8103; phase asahi GS1, card
//! GZ2 of `hv/docs/plans/phase-asahi/GS1-GPU.md`): GP-a steps 1 to 3. The
//! `sgx` block with the nine registers the driver reads (GF3), the GPU's
//! firmware as a program of ours behind its ASC (GD1): the magic number in
//! the handoff when the CPU starts (GF5), the endpoints 0x20 and 0x21
//! (GF6), the init data read through the kernel's half of the UAT
//! (`agx/uat.rs`, `agx/initdata.rs`), and `Initialize` on the device
//! control channel (GF7). The ASC and its mailbox are those of Z8
//! (`asc.rs`, `mailbox.rs`, `rtkit.rs`).
//!
//! Sources: GW1, the Asahi fork at `asahi-7.3.4-2`: `regs.rs` (the
//! registers and how the driver decodes them), `gpu.rs` (the endpoints,
//! the messages and their fields, the order of `init`, the RTKit buffers in
//! the kernel's half), `driver.rs` (the order of the probe), `hw/t8103.rs`
//! (the limits of T8103) and the files of `uat.rs` and `initdata.rs`; GW3,
//! m1n1 v1.9.9 `src/kboot_gpu.c` (the core mask it reads at +0xd01500).
//! Read for facts under D3, nothing copied. No Apple file (C1).
//!
//! The ID registers hold values of ours inside the driver's table of T8103
//! (V3, GU5): generation 4 (G13), variant 2 (G), revision 0x11 (B1), one
//! cluster of eight cores with eight fragment units, four GPs, and every
//! core in the first mask. Mesa names the GPU from the kernel's generation,
//! variant and revision alone ("Apple M1 (G13G B1)"); it needs no other
//! value of these registers (GU5, Mesa's `agx_device.c`). Mark D for
//! `ID_UNK08` and `ID_UNK18`, which the driver only prints.
//!
//! Card GZ3 adds GP-a steps 4 to 6 (`agx/queue.rs`): the pipe doorbells
//! and the work queues they name, the jobs and their microsequences, the
//! stamps, timestamps and the `Flag` event with the receive doorbell, the
//! user contexts of the UAT (`uat::UserVm`) and the flush requests of the
//! firmware control channel. The renderer draws nothing (`NullRenderer`).
//!
//! Card GZ5 adds the host renderer (`agx/vulkan.rs`): a Vulkan device on
//! the render node of the description, guest RAM imported as buffer memory,
//! the address table from the UAT, the render pass of a fragment job with
//! the attachments its end-of-tile program stores (`agx/target.rs`), and
//! their write-back to guest RAM in their guest layouts (GD3, GD4, GD6).
//!
//! What the firmware model does with what the driver sends, by GD8: a
//! message it does not handle is one log line and no answer. The device
//! control messages are consumed, so the driver that waits for its read
//! pointer sees them taken: `Initialize`; `DestroyContext`, which drops
//! the translations and the queues of the context it names; and
//! `RecoverChannel`. The channel is read on its doorbell and once when the
//! init message comes, for what the driver put there before (YC4). `GrowTVBAck` is taken with no effect (GX3), and so is
//! the message that Apple's driver sends after `Initialize` (YC4). Of the
//! messages of 27.3.1 the model knows `Initialize`, `DestroyContext` (card
//! #3526) and `RecoverChannel` (card #3581). Each other one is taken with no effect and named once in the log.
//!
//! Card GZ4 adds GP-a step 7, the error conversation (`agx/queue.rs`): the
//! fault information register of `sgx` ([`FaultRegister`], shared by the
//! block and the firmware), `Fault` and `Timeout` with the firmware's halt
//! and the driver's `resume`, which [`Firmware::poll`] looks for because
//! the driver rings no doorbell for it, `ChannelError` and
//! `RecoverChannel`, and `DestroyContext`. The power domain `ps_gfx` going
//! off takes the GPU's state with it ([`Firmware::power_off`], wired by the
//! machine to the power manager): the ASC's CPU is stopped when the
//! driver binds again. The timestamps of jobs carry on from the last one
//! after a restore in a new process (reviewer note N2 of #1711).
//!
//! Card GZ7 adds GP-b steps 1 and 3 as values: the table of the 84
//! structures of the command stream with its reader (`agx/cmdbuf.rs`), and
//! the walk of a vertex job's VDM stream to its draws, each with the vertex
//! and PPP state current at it (`agx/vdm.rs`). Card GZ7c draws them
//! (`agx/draw.rs`): a vertex job leaves its stream for the fragment job
//! that follows it, which walks it and records each draw, with its two
//! translated shaders, between the background program and the store (GD3).
//!
//! Card GZ10 adds the textures of GP-b step 5 as values: the texture,
//! sampler and border descriptors (`agx/texture.rs`), the three layouts of
//! GF16 with mipmaps, layers, cubes, 3D and the metadata of a compressed
//! image, converted to the host form and back (`agx/miptree.rs`), and the
//! ETC2 and EAC formats the host lacks decoded on its CPU (`agx/etc.rs`,
//! GH6). No draw samples them yet. Card GZ10b keeps their host forms in
//! a cache (`agx/texcache.rs`) that drops an image when the guest writes one
//! of its pages, which the emulator's watch words log (`PageWatch`, GU2).
//!
//! Card GZ14 (GS2, GP-e) walks a compute job's CDM stream to its launches
//! in the three modes (`agx/cdm.rs`) and reads each launch's grid and
//! kernel (`agx/compute.rs`). A launch that runs threads fails the job by
//! name until kernels are dispatched, where the job completed with nothing
//! done before (GF31).
//!
//! # The thread of the renderer (card #3182, GD36 of `GS1-GPU.md`)
//!
//! In a machine the renderer runs on a thread of its own (`agx/thread.rs`),
//! one job at a time in the order of the queues, and the vCPUs run beside it.
//! What a vCPU, the display, a pause or a restore can touch during a job, and
//! the rule that keeps it right:
//!
//! - **The end of a job**: the stamps, the timestamps, the queue's pointers and
//!   the `Flag` are written when the renderer returned, so after every write of
//!   the job ([`Engine::land`]). The display reads a surface when the guest
//!   swaps to it, which it does after that end.
//! - **The memory that a job reads and the caches kept of it**: a page is
//!   armed in the page watch before it is read (`agx/kept.rs`,
//!   `agx/texcache.rs`), so a write of a vCPU during the job is in what the job
//!   reads or in the log that the next job takes.
//! - **The page tables**: a job keeps each translation from its first use to
//!   its end, and the next job reads the tables again. A flush request is
//!   answered at once, for the driver of macOS waits a fraction of a second
//!   for it: a driver unmaps only what no running job uses. The handoff lock
//!   and the current slot are the firmware's for the whole job.
//! - **The streams of the vertex jobs**: the guest queues more renders while a
//!   job runs, from several queues of one context too, so a fragment job takes
//!   the stream of the vertex job that its barrier names
//!   ([`QueueState::stream_of`]).
//! - **A doorbell** notes its queue and starts nothing.
//! - **A `DestroyContext` of the job's context, a stop of the CPU, the power
//!   domain, the init message**: first every job that is ready ends, inside the
//!   call, as when the vCPU ran them ([`Firmware::drain`]). At 27.3.1 the vCPU
//!   does not wait at a `DestroyContext`: the message waits in its channel for
//!   the jobs of the context (card #3602). No boot has shown one that meets a
//!   job.
//! - **A sleep** does the same for a limited time. No other job starts until
//!   the firmware wakes, also not at the stop of the CPU that follows, and then
//!   the queues go on ([`Firmware::sleeps`], card #3578). At 27.3.1 the vCPU
//!   does not wait: the acknowledgement of the sleep comes at the end of the
//!   last job (card #3602).
//! - **A halt on request**: the end of the job in the air answers it, and the
//!   call does not wait for a render. A job that goes on is stopped before its
//!   next submission: a compute job at once, or [`HALT_COMPUTE_NS`] after the
//!   request when that can be for a render that waits, a render [`HALT_RENDER_NS`] after
//!   the request ([`Firmware::request_halt`], stops G2402 and G1410, cards
//!   #3602 and #3673). Until the answer no compute job starts
//!   ([`HALT_OTHERS_NS`], stop G3520, card #3863).
//! - **A pause, a snapshot, a restore, a reset, the end of the VM**: the job in
//!   the air ends and no other starts ([`Firmware::hold`],
//!   [`Firmware::settle`]). So a saved state holds no job, and nothing writes
//!   guest memory under the save. A reset and a restore drop every cache of
//!   the renderer.

mod apart;
pub mod astc;
pub mod background;
pub(crate) mod builds;
#[cfg(test)]
mod builds_tests;
mod build_line;
#[cfg(test)]
mod build_line_tests;
pub mod cdm;
#[cfg(test)]
pub mod cdm_fuzzing;
pub mod cmdbuf;
pub mod cmdbuf_table;
pub mod compute;
pub mod costs;
pub mod draw;
pub mod eot;
pub mod etc;
#[cfg(any(test, fuzzing))]
pub mod fuzzing;
#[cfg(any(test, fuzzing))]
pub mod fuzzing_27;
pub mod general;
pub mod hold;
pub mod image;
#[cfg(test)]
mod image_address_tests;
#[cfg(test)]
mod image_atomic_tests;
#[cfg(test)]
mod image_block_tests;
#[cfg(test)]
mod image_compressed_tests;
#[cfg(test)]
mod image_ms_tests;
#[cfg(test)]
mod image_tests;
pub mod initdata;
pub mod interchange;
#[cfg(test)]
mod interchange_tests;
pub mod jobs;
pub mod kept;
pub mod late;
pub mod miptree;
mod parts;
#[cfg(test)]
mod pipeline_key_tests;
pub mod prepared;
#[cfg(test)]
mod prepared_tests;
pub mod probe_set;
#[cfg(test)]
pub mod probe_set_fuzzing;
#[cfg(test)]
mod probe_set_tests;
pub mod queue;
pub mod sampling;
pub mod shader_cache;
pub mod shader_list;
pub mod spares;
pub mod sparse;
#[cfg(test)]
mod sparse_tests;
pub mod spent;
#[cfg(test)]
mod spill_tests;
pub mod target;
pub mod texcache;
pub mod texture;
#[cfg(test)]
pub mod texture_fuzzing;
pub mod thread;
pub mod uat;
pub mod vdm;
#[cfg(test)]
pub mod vdm_fuzzing;
pub mod vulkan;
pub mod xr;
pub mod zs;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::apple::rtkit::{Dma, Rtkit};
use crate::{BusDevice, GuestMemory};

use initdata::{InitData, device_control, state};
use queue::{Engine, Flight, NullRenderer, QueueState, Renderer, Stop};
use thread::{Hardware, Landed, RenderThread};
use uat::{Handoff, KernelVm, UserVm};

/// The size of the `sgx` block (`reg` of the Linux node).
pub const SGX_SIZE: u64 = 0x100_0000;

/// The registers of `sgx` that the driver reads (`regs.rs`).
pub mod regs {
    pub const FAULT_INFO: u64 = 0x1_7030;
    pub const FAULT_INFO_HIGH: u64 = 0x1_7034;
    pub const CORE_MASK_0: u64 = 0xd0_1500;
    pub const CORE_MASK_1: u64 = 0xd0_1514;
    pub const ID_VERSION: u64 = 0xd0_4000;
    pub const ID_UNK08: u64 = 0xd0_4008;
    pub const ID_COUNTS_1: u64 = 0xd0_4010;
    pub const ID_COUNTS_2: u64 = 0xd0_4014;
    pub const ID_UNK18: u64 = 0xd0_4018;
    pub const ID_CLUSTERS: u64 = 0xd0_401c;
}

/// The values of the ID registers: generation 4 in bits 31:24, variant 2
/// in 23:16, revision B1 (0x11) in 15:8.
pub const ID_VERSION: u32 = 0x0402_1100;
pub const ID_UNK08: u32 = 0;
/// Cores per cluster in bits 7:0, fragment units in 15:8.
pub const ID_COUNTS_1: u32 = 0x0808;
/// GPs in bits 23:16.
pub const ID_COUNTS_2: u32 = 0x4 << 16;
pub const ID_UNK18: u32 = 0;
/// Clusters in bits 19:12.
pub const ID_CLUSTERS: u32 = 1 << 12;
/// Every core of the one cluster is there.
pub const CORE_MASK_0: u32 = 0xff;
pub const CORE_MASK_1: u32 = 0;

/// The log target of the line of each completed job, at debug (N1 of
/// #1846): `vmlab_hv_devices::apple::agx::jobs=debug` shows them alone.
pub const JOB_LOG: &str = "vmlab_hv_devices::apple::agx::jobs";

/// The endpoints of the firmware (GF6).
pub const EP_FIRMWARE: u8 = 0x20;
pub const EP_DOORBELL: u8 = 0x21;

/// The type of a message of the endpoints, in bits 63:48.
pub const MSG_SHIFT: u32 = 48;
pub const MSG_INIT: u64 = 0x81;
pub const MSG_TX_DOORBELL: u64 = 0x83;
pub const MSG_FWCTL: u64 = 0x84;
/// The driver asks the firmware to halt (card #2860, GPU YC4c): on 0x21,
/// m1n1's `HaltMsg` and Asahi's `MSG_HALT` ("Halt the firmware (?)").
/// Apple's driver of 13.5 sends it 5 s after a job of its gave
/// `ChannelError` (run g7, mark TR), and 5 s after a job started that still
/// runs (card #3220). It panics when the halt takes too long.
pub const MSG_HALT: u64 = 0x85;
/// The one message the driver takes from the firmware: on 0x20.
pub const MSG_RX_DOORBELL: u64 = 0x42;
/// The init data's kernel VA, its low 44 bits.
pub const INIT_DATA_BITS: u32 = 44;
/// The doorbells of the driver's channels.
pub const DOORBELL_KICKFW: u64 = 0x10;
pub const DOORBELL_DEVCTRL: u64 = 0x11;

/// The type field of a message of the firmware's endpoints.
pub fn msg_type(msg: u64) -> u64 {
    msg >> MSG_SHIFT
}

/// The kernel VA of the low 44 bits of `value`, sign-extended from bit 43
/// into the upper half (`INIT_DATA_MASK` of `gpu.rs`, and the 44 bits of
/// RTKit's buffer messages).
pub fn kernel_va(value: u64) -> u64 {
    let low = value & ((1 << INIT_DATA_BITS) - 1);
    if low & (1 << (INIT_DATA_BITS - 1)) != 0 {
        low | !((1 << INIT_DATA_BITS) - 1)
    } else {
        low
    }
}

/// The UAT regions the boot stage reserves (GF2), as physical addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Regions {
    /// `gfx-handoff`, Linux's `uat-handoff`.
    pub handoff: u64,
    /// `gfx-shared-region`, Linux's `uat-pagetables`: the kernel's table.
    pub pagetables: u64,
    /// `gpu-region`, Linux's `uat-ttbs`: the context table.
    pub ttbs: u64,
}

/// The fault information register (card GZ4): the firmware writes it, and
/// the driver reads it through `sgx` after a `Fault`.
pub type FaultRegister = Arc<AtomicU64>;

/// The `sgx` block: the nine registers, every other offset reads 0 and is
/// logged once (`3d:G3f`).
#[derive(Default)]
pub struct Sgx {
    logged: BTreeSet<u64>,
    fault: FaultRegister,
}

impl Sgx {
    pub fn new() -> Self {
        Self::default()
    }

    /// The block whose fault information is the firmware's register.
    pub fn with_fault(fault: FaultRegister) -> Self {
        Self {
            logged: BTreeSet::new(),
            fault,
        }
    }

    pub fn read_register(&mut self, offset: u64) -> u32 {
        match offset {
            regs::ID_VERSION => ID_VERSION,
            regs::ID_UNK08 => ID_UNK08,
            regs::ID_COUNTS_1 => ID_COUNTS_1,
            regs::ID_COUNTS_2 => ID_COUNTS_2,
            regs::ID_UNK18 => ID_UNK18,
            regs::ID_CLUSTERS => ID_CLUSTERS,
            regs::CORE_MASK_0 => CORE_MASK_0,
            regs::CORE_MASK_1 => CORE_MASK_1,
            // Bit 0 says a fault is held (GZ4).
            regs::FAULT_INFO => self.fault.load(Ordering::SeqCst) as u32,
            regs::FAULT_INFO_HIGH => (self.fault.load(Ordering::SeqCst) >> 32) as u32,
            _ => {
                if self.logged.insert(offset) {
                    log::warn!("apple/sgx: a read of {offset:#x}, which the model does not decode");
                }
                0
            }
        }
    }
}

impl BusDevice for Sgx {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let aligned = offset & !3;
        let mut value = u64::from(self.read_register(aligned));
        if data.len() == 8 {
            value |= u64::from(self.read_register(aligned + 4)) << 32;
        }
        let bytes = value.to_le_bytes();
        let within = (offset - aligned) as usize;
        for (byte, value) in data
            .iter_mut()
            .zip(bytes[within..].iter().chain(std::iter::repeat(&0)))
        {
            *byte = *value;
        }
    }

    fn write(&mut self, offset: u64, _data: &[u8]) {
        // The driver writes no register of `sgx` (GF3).
        if self.logged.insert(offset | 1 << 63) {
            log::warn!("apple/sgx: a write of {offset:#x}, which the model does not decode");
        }
    }
}

/// What the firmware model keeps between messages, in a snapshot.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FirmwareState {
    /// The magic number waits for the handoff lock.
    #[serde(default)]
    pub magic_pending: bool,
    /// What the init message gave, once it was read.
    #[serde(default)]
    pub init: Option<InitData>,
    /// The driver's `Initialize` arrived.
    #[serde(default)]
    pub initialized: bool,
    /// The work queues with work, and the slots that fired (GZ3).
    #[serde(default)]
    pub queues: QueueState,
    /// The fault information register (GZ4).
    #[serde(default)]
    pub fault_info: u64,
    /// The last timestamp a job wrote, from which the next carries on.
    #[serde(default)]
    pub last_timestamp: u64,
    /// The firmware sleeps: no job starts until it wakes (card #3578).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub asleep: bool,
}

/// Host time in nanoseconds for the timestamps of jobs (GX4): monotonic,
/// from the first use in this process.
pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

fn host_clock() -> Clock {
    static ORIGIN: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let origin = *ORIGIN.get_or_init(std::time::Instant::now);
    Arc::new(move || origin.elapsed().as_nanos() as u64)
}

/// The GPU's firmware, as the function of its ASC.
pub struct Firmware {
    vm: KernelVm,
    /// The renderer and the translations: the render thread has them while a
    /// job is in the air.
    hardware: Option<Hardware>,
    thread: Option<RenderThread>,
    flight: Option<Flight>,
    /// When the job in the air started, by the clock of a call.
    flown: u64,
    /// The machine is paused: no job starts.
    held: bool,
    /// The queue whose job landed last ([`Engine::next`]).
    next: Option<u64>,
    clock: Clock,
    regions: Regions,
    state: FirmwareState,
    /// The interface that the guest's driver speaks, or the release that the
    /// model has no interface of.
    interface: Result<initdata::Version, String>,
    fault: FaultRegister,
    /// What is added to the clock so that the timestamps carry on after a
    /// restore.
    clock_offset: u64,
    /// The word to the job in the air that it is to end (card #3220).
    stop: Stop,
    /// The number of the driver's halt request that the end of the last job in
    /// [`Self::awaited`] answers (stops G2402, G1410 and G2670).
    halting: Option<u64>,
    /// When that request came, by [`Self::call_clock`].
    asked: u64,
    /// The request is for the compute job in the air, or can only be for it: the
    /// job stops at once.
    hurries: bool,
    /// The queues whose job was in the air or waited for a pipeline at that
    /// request, each until its job is over.
    awaited: Vec<u64>,
    /// A `DestroyContext` of the driver of 27.3.1 stays in the device control
    /// channel until the jobs of its context are over (card #3602).
    control_waits: bool,
    /// Since when the firmware of 27.3.1 goes to sleep and ends its jobs
    /// first (card #3602), by the clock of a call.
    falls_asleep: Option<u64>,
    /// What was logged once already.
    logged: BTreeSet<String>,
    id: String,
    /// Host time in nanoseconds for the time of a call (GD35): the
    /// timestamps' clock without the offset of a restore.
    call_clock: Clock,
    /// The jobs the renderer was given, counted for the line of a long
    /// call (GD35).
    ran: u64,
    /// The jobs that the renderer ended, with whatever result
    /// ([`Self::job_count`]).
    ended: Arc<AtomicU64>,
    /// The last line of a long call, for a test.
    long_call: Option<String>,
    /// The last lines about a halt request and a long compute job, for a test.
    halt_lines: Vec<String>,
}

/// A call that ran a job and held its thread longer than this gets a line
/// at WARN (GD35, GU32).
pub const LONG_CALL_NS: u64 = 1_000_000_000;

/// A compute job that ran longer than this gets a line at its end (stop G3520,
/// card #3863): the driver asks for a halt 5 s after the start of a job.
pub const LONG_COMPUTE_NS: u64 = 4_000_000_000;

/// How long the job in the air may go on after the driver asked for a halt
/// (card #3220). A job of a few milliseconds ends by itself in it, so that a
/// request which meets a new job by chance fails none.
pub const HALT_GRACE: std::time::Duration = std::time::Duration::from_millis(20);
/// How long a halt request waits for a render that waits for a pipeline of the
/// host (stop G2675, card #3645). The driver asks when the render takes longer
/// than 5 s, so with these 5 s the render has the time of one job. The guest
/// panicked when two pipelines took longer than 18 s and its request had no
/// answer.
pub const HALT_BUILDS_NS: u64 = 5_000_000_000;
/// How long after the driver asked for a halt a render that it did not ask for
/// may still start, while the answer waits for a pipeline of the host (stop
/// G3520, card #3863, mark D). The answer needs the GPU free at
/// [`HALT_BUILDS_NS`], and a render can build its own pipelines for over 3 s
/// (TR). A compute job does not start at all in that time: one ran for 11 s, the
/// answer waited behind it, and the guest panicked 7 s after its request.
pub const HALT_OTHERS_NS: u64 = 2_000_000_000;
/// How long a compute job may go on after the driver asked for a halt, when a
/// render waits for a pipeline of the host and the request can be for that one
/// (stop G3520, mark D). The stop comes before the next submission, and a job can
/// be in the build of a kernel, which took up to 3 s (TR).
pub const HALT_COMPUTE_NS: u64 = 2_000_000_000;
/// How long a render that runs may go on after the driver asked for a halt
/// (stop G1410, card #3673, mark D). It is then stopped before its next
/// submission. The driver of 13.5 gives up between 6 and 7 s after its request
/// and the guest panics (TR), so the submission in the air has the 2 s after
/// which the host's driver ends it. The driver asks 5 s after the start of the
/// job: a render has 9 s of the 10 s of [`queue::JOB_DEADLINE_NS`].
pub const HALT_RENDER_NS: u64 = 4_000_000_000;
/// How long a render that waited for a pipeline runs at least when it starts
/// again near or past [`HALT_RENDER_NS`] (card #3747, mark D). A render that
/// waits alone starts at [`HALT_BUILDS_NS`] at the latest, so it is told to stop
/// before the driver of 13.5 gives up. A frame of 46 draws took 0.25 s (TR).
pub const HALT_RESTART_NS: u64 = 500_000_000;

/// How long the firmware goes on with the jobs that are ready after the AP
/// told it to sleep (stop G2350, card #3578, mark D). Apple's driver of 27.3.1
/// gives the whole sleep of the machine 35 s (TR), and a guest that was left
/// alone had 35 s of renders queued. The job that runs at the limit ends too.
/// [`queue::JOB_DEADLINE_NS`] cuts it between two submissions only, so one long
/// submission or pipeline build has no limit (stop G2511, card #3602).
pub const SLEEP_DRAIN_NS: u64 = 5_000_000_000;

/// The line of GD35 for a call that ran `jobs` jobs in `took` ns on the
/// thread `thread`: `None` at or under [`LONG_CALL_NS`] or with no job.
pub fn long_call_line(took: u64, jobs: u64, thread: &str) -> Option<String> {
    (jobs > 0 && took > LONG_CALL_NS).then(|| {
        format!(
            "one call on the thread {thread} ran {jobs} job{} in {}.{:03} s",
            if jobs == 1 { "" } else { "s" },
            took / 1_000_000_000,
            took % 1_000_000_000 / 1_000_000
        )
    })
}

/// `ns` in seconds, for a line of the log.
fn seconds(ns: u64) -> String {
    format!(
        "{}.{:03} s",
        ns / 1_000_000_000,
        ns % 1_000_000_000 / 1_000_000
    )
}

impl Firmware {
    pub fn new(id: impl Into<String>, memory: GuestMemory, regions: Regions) -> Self {
        Self {
            vm: KernelVm::new(memory.clone(), regions.ttbs),
            hardware: Some(Hardware {
                users: UserVm::new(memory, regions.ttbs),
                renderer: Box::new(NullRenderer::default()),
                lost: false,
            }),
            thread: None,
            flight: None,
            flown: 0,
            held: false,
            next: None,
            clock: host_clock(),
            regions,
            state: FirmwareState::default(),
            interface: Ok(initdata::Version::default()),
            fault: FaultRegister::default(),
            clock_offset: 0,
            stop: Stop::default(),
            halting: None,
            asked: 0,
            hurries: false,
            awaited: Vec::new(),
            control_waits: false,
            falls_asleep: None,
            logged: BTreeSet::new(),
            id: id.into(),
            call_clock: host_clock(),
            ran: 0,
            ended: Arc::default(),
            long_call: None,
            halt_lines: Vec::new(),
        }
    }

    /// RTKit's buffers are in the kernel's half of the UAT: the driver maps
    /// them there (`shmem_alloc`), so the coprocessor writes them through
    /// it. A buffer message carries the low 44 bits of the VA, which the
    /// firmware extends into the upper half as it does the init data's.
    pub fn dma(memory: GuestMemory, regions: Regions) -> Dma {
        let vm = KernelVm::new(memory, regions.ttbs);
        Arc::new(move |va, bytes: &[u8]| vm.write(kernel_va(va), bytes).is_ok())
    }

    /// Another renderer in place of the one that draws nothing.
    pub fn with_renderer(mut self, renderer: Box<dyn Renderer>) -> Self {
        self.hardware().renderer = renderer;
        self.hand_stop();
        self
    }

    /// The renderer holds jobs back by the orders in the file `order`
    /// ([`hold`]), when there is one.
    pub fn with_hold(mut self, order: Option<std::path::PathBuf>) -> Self {
        if let Some(order) = order {
            let hardware = self.hardware();
            let inner =
                std::mem::replace(&mut hardware.renderer, Box::new(NullRenderer::default()));
            hardware.renderer = Box::new(hold::Held::new(inner, order));
            self.hand_stop();
        }
        self
    }

    fn hand_stop(&mut self) {
        let stop = self.stop.clone();
        self.hardware().renderer.stop_by(stop);
    }

    /// The interface of the macOS release `release` in place of the one of
    /// 13.5 (card #3261). A release that the model has no table of gets its
    /// init data refused by that name.
    pub fn with_release(mut self, release: &str) -> Self {
        self.interface = initdata::Version::of_release(release).ok_or_else(|| release.to_string());
        self
    }

    /// The renderer runs on `thread` from now on. The thread's waker has the
    /// firmware poll.
    pub fn set_thread(&mut self, thread: RenderThread) {
        self.drain();
        self.thread = Some(thread);
    }

    /// The renderer and the translations, with no job in the air.
    fn hardware(&mut self) -> &mut Hardware {
        self.hardware.as_mut().expect("no job is in the air")
    }

    /// Whether the render thread has a job.
    pub fn flying(&self) -> bool {
        self.flight.is_some()
    }

    /// Wait for the job in the air and end it. No other starts. `true` when
    /// the driver is to get the receive doorbell.
    pub fn settle(&mut self) -> bool {
        let held = std::mem::replace(&mut self.held, true);
        let mut ring = false;
        while self.flight.is_some() {
            let landed = self.thread.as_ref().expect("a job in the air").wait();
            ring |= self.land(landed);
        }
        self.held = held;
        ring
    }

    /// The driver asks for a halt with the number `number`. The request of a job
    /// in the air is answered at the end of that job ([`Self::land`]), and the
    /// vCPU goes on: a render can take seconds, and the guest panics when a CPU
    /// stands for half a second with one of its locks, or before the lock of
    /// this model that another vCPU has (stop G2402, card #3602). A compute job
    /// gets [`HALT_GRACE`] to end by itself, is then told to stop, and mostly
    /// ends in the same time again. The jobs behind it wait for the answer
    /// alone. When a render waits for a build too, only a compute job as old as
    /// one that the driver asks for stops at once, and a younger one after
    /// [`HALT_COMPUTE_NS`] (G3520). A render gets [`HALT_RENDER_NS`] ([`Self::stop_late_job`]), and
    /// one that waits for a build [`HALT_BUILDS_NS`] (G2675). When the build is
    /// there first, that render starts again after the request, and has the
    /// limit of a render from the request on, not from its new start (card
    /// #3747). Until the answer no compute job starts, and no other render after
    /// [`HALT_OTHERS_NS`] (G3520). A single submission of the host has no limit here (stop G2511).
    /// `true` as [`Self::settle`].
    fn request_halt(&mut self, number: u64) -> bool {
        // A render that waits for a pipeline of the host is the one that takes
        // the driver too long: the answer comes at its end (G2670).
        let builds = self.state.queues.builds();
        let met = self.met();
        if self.flight.is_none() && !builds {
            self.halt_line(format!("{met}: answered at once"));
            return self.with_engine(|engine, state, _| {
                engine.halt_on_request(&mut state.queues, number, false)
            });
        }
        let in_air = self.flight.as_ref();
        // The driver asks 5 s after the start of a job. So a compute job of that
        // age is the one that it means, whatever else waits (G3520).
        let age = (self.call_clock)().saturating_sub(self.flown);
        let computes = in_air.is_some_and(|f| f.pipe() == queue::pipe::COMPUTE)
            && (!builds || age >= LONG_COMPUTE_NS);
        // A second request before the answer changes neither the limit nor the
        // jobs that it is for.
        if self.halting.is_none() {
            self.asked = (self.call_clock)();
            let in_air = in_air.map(|flight| flight.queue());
            let waits = self.state.queues.builds.iter().map(|(queue, _)| *queue);
            self.awaited = in_air.into_iter().chain(waits).collect();
            self.hurries = false;
        }
        self.hurries |= computes;
        self.halting = Some(number);
        let mut ring =
            self.with_engine(|engine, state, _| engine.halt_is_open(&state.queues, number));
        let mut told = match &self.flight {
            None => "nothing to stop",
            Some(_) if computes => "it ended by itself",
            Some(_) if builds => "not told to stop yet, because a render waits for a pipeline",
            Some(_) => "not told to stop yet, because it is a render",
        };
        for stop in [false, true] {
            if !computes || self.flight.is_none() {
                break;
            }
            if stop {
                told = "told to stop";
            }
            self.stop.store(stop, Ordering::SeqCst);
            let thread = self.thread.as_ref().expect("a job in the air");
            if let Some(landed) = thread.wait_for(HALT_GRACE) {
                ring |= self.land(landed);
            }
        }
        self.halt_line(format!("{met}: {told}"));
        ring
    }

    /// What a halt request meets, for the log: the job in the air with its age,
    /// and the jobs that wait for a pipeline of the host.
    fn met(&self) -> String {
        let now = (self.call_clock)();
        let job = match &self.flight {
            None => "no job in the air".into(),
            Some(flight) => {
                let pipe = ["vertex", "fragment", "compute"][flight.pipe() as usize];
                let age = seconds(now.saturating_sub(self.flown));
                format!("a {pipe} job of {age} in the air")
            }
        };
        let waits = self.state.queues.builds.len();
        let open = if self.halting.is_some() {
            ", a request before it has no answer yet"
        } else {
            ""
        };
        format!("the driver asks for a halt: {job}, {waits} that wait for a pipeline{open}")
    }

    /// A line about a halt request (stop G3520, card #3863), with the time of
    /// the call clock.
    fn halt_line(&mut self, line: String) {
        let line = format!("G3520: {line}");
        log::info!("{}: at {}, {line}", self.id, seconds((self.call_clock)()));
        if cfg!(test) {
            self.halt_lines.push(line);
        }
    }

    /// The jobs of the halt request `number` are over: it gets its answer.
    fn answer_halt(&mut self, number: u64) -> bool {
        let took = seconds((self.call_clock)().saturating_sub(self.asked));
        let queues = &mut self.state.queues;
        let waited = queues.queues.iter().filter(|q| queues.waits_for_halt(q));
        let waited = waited.count();
        queues.open_halt = None;
        self.halt_line(format!(
            "the halt request is answered {took} after it came, {waited} queue(s) waited for it"
        ));
        self.with_engine(|engine, state, _| engine.halt_on_request(&mut state.queues, number, true))
    }

    /// The job that the driver's request for a halt waits for goes on for too
    /// long: it stops before its next submission (stops G1410 and G3520). A
    /// render can have started again after the request, when its pipeline was
    /// there (card #3747). Any other job that started after the request goes on.
    fn stop_late_job(&mut self) {
        let Some(flight) = self.flight.as_ref().filter(|_| self.halting.is_some()) else {
            return;
        };
        let limit = if flight.pipe() != queue::pipe::COMPUTE {
            let limit = self.asked.saturating_add(HALT_RENDER_NS);
            limit.max(self.flown.saturating_add(HALT_RESTART_NS))
        } else if self.hurries {
            self.asked
        } else {
            self.asked.saturating_add(HALT_COMPUTE_NS)
        };
        if self.awaited.contains(&flight.queue()) && (self.call_clock)() >= limit {
            let first = !self.stop.swap(true, Ordering::SeqCst);
            if first {
                let after = seconds((self.call_clock)().saturating_sub(self.asked));
                self.halt_line(format!("the job is told to stop {after} after the request"));
            }
        }
    }

    /// Wait for every job that is ready, as a call does that runs its jobs in
    /// place. While the machine is held only the job in the air is waited
    /// for. `true` as [`Self::settle`].
    pub fn drain(&mut self) -> bool {
        let mut ring = false;
        while self.flight.is_some() {
            ring |= self.settle();
            ring |= self.look();
        }
        ring
    }

    /// The machine pauses, or runs again: while it is held the job in the air
    /// ends and none starts. `true` as [`Self::settle`].
    pub fn hold(&mut self, held: bool) -> bool {
        self.held = held;
        self.settle()
    }

    /// Whether the machine holds the jobs.
    pub fn held(&self) -> bool {
        self.held
    }

    /// Whether the jobs run on a thread of their own.
    pub fn beside(&self) -> bool {
        self.thread.is_some()
    }

    /// The render thread is done with a job: the firmware ends it. `true` as
    /// [`Self::settle`].
    fn land(&mut self, mut landed: Landed) -> bool {
        self.ended.fetch_add(1, Ordering::Relaxed);
        let took = (self.call_clock)().saturating_sub(self.flown);
        if let Some(line) = long_call_line(took, 1, thread::NAME) {
            log::warn!("{}: {line}, {}", self.id, landed.spent);
            self.long_call = Some(line);
        }
        // The stop was for this job.
        let told = self.stop.swap(false, Ordering::SeqCst);
        let computes = |flight: &Flight| flight.pipe() == queue::pipe::COMPUTE;
        if took > LONG_COMPUTE_NS && self.flight.as_ref().is_some_and(computes) {
            let told = if told { "" } else { "not " };
            let took = seconds(took);
            self.halt_line(format!(
                "a compute job ends after {took}, {told}told to stop"
            ));
        }
        // The driver of 13.5 panics at the event of a job that ran too long, and
        // recovers from the error of a stopped one (card #3220). It asked for a
        // halt, so it gets that one.
        if self.halting.is_some()
            && let Err(queue::RenderError::Late(why) | queue::RenderError::Lost(why)) =
                &landed.result
        {
            landed.result = Err(queue::RenderError::Stopped(why.clone()));
        }
        let held = self.held;
        self.held |= self.halting.is_some();
        let queue = self.flight.as_ref().map(|flight| flight.queue());
        let mut ring = self.with_engine(|engine, state, _| engine.land(&mut state.queues, landed));
        self.held = held;
        let builds = &self.state.queues.builds;
        if self.flight.is_none() && !builds.iter().any(|(info, _)| Some(*info) == queue) {
            self.awaited.retain(|info| Some(*info) != queue);
        }
        match &self.flight {
            // A second start operation of the same command.
            Some(_) => self.stop_late_job(),
            // A job that the request is for is not over: it waits for a pipeline
            // (G2670), or for the end of this one to start again (card #3747).
            None if !self.awaited.is_empty() => {}
            None => {
                if let Some(number) = self.halting.take() {
                    ring |= self.answer_halt(number);
                }
            }
        }
        ring
    }

    /// Another clock for the timestamps, for a test.
    pub fn with_clock(mut self, clock: Clock) -> Self {
        self.clock = clock;
        self
    }

    /// The check of the writes after a job's end ([`late`]), on both views
    /// of guest memory.
    pub fn with_late_writes(mut self, late: late::Watch) -> Self {
        self.vm.late.clone_from(&late);
        self.hardware().users.late = late;
        self
    }

    /// Whether the check of the late writes is on.
    pub fn checks_late_writes(&self) -> bool {
        self.vm.late.is_some() || self.users().late.is_some()
    }

    /// Another clock for the time of a call, for a test.
    pub fn set_call_clock(&mut self, clock: Clock) {
        self.call_clock = clock;
    }

    /// The last line of a call past [`LONG_CALL_NS`] (GD35).
    pub fn long_call(&self) -> Option<&str> {
        self.long_call.as_deref()
    }

    /// Run `call`, a call of the AP into the firmware, and note its host
    /// time when it ran a job (GD35): past [`LONG_CALL_NS`], one line at
    /// WARN with the time, the count of jobs and the thread. A call runs
    /// every job that is ready (GF64), so this is how long it held the
    /// thread that made it (GU32). A job of the render thread is timed when
    /// it lands, and is none of the call that started it.
    fn timed<T>(&mut self, call: impl FnOnce(&mut Self) -> T) -> T {
        let started = (self.call_clock)();
        let before = self.ran;
        let out = call(self);
        let jobs = self.ran.wrapping_sub(before);
        if jobs > 0 && self.thread.is_none() {
            self.ended.fetch_add(jobs, Ordering::Relaxed);
            let took = (self.call_clock)().saturating_sub(started);
            let thread = std::thread::current();
            if let Some(line) = long_call_line(took, jobs, thread.name().unwrap_or("unnamed")) {
                log::warn!("{}: {line}", self.id);
                self.long_call = Some(line);
            }
        }
        out
    }

    /// The count of the jobs that the renderer ended, for the display's wait
    /// for a fence (card #3573).
    pub fn job_count(&self) -> Arc<AtomicU64> {
        self.ended.clone()
    }

    /// The fault information register, for the `sgx` block.
    pub fn fault_register(&self) -> FaultRegister {
        self.fault.clone()
    }

    /// The translations, with no job in the air.
    pub fn users(&self) -> &UserVm {
        &self.hardware.as_ref().expect("no job is in the air").users
    }

    pub fn state(&self) -> &FirmwareState {
        &self.state
    }

    pub fn regions(&self) -> Regions {
        self.regions
    }

    fn once(&mut self, what: String) {
        if self.logged.insert(what.clone()) {
            log::warn!("{}: {what}", self.id);
        }
    }

    /// The ASC's CPU starts (`RUN`): the firmware writes its magic number
    /// into the handoff before RTKit boots (GF5).
    pub fn cpu_started(&mut self) {
        self.state = FirmwareState {
            magic_pending: true,
            ..FirmwareState::default()
        };
        self.poll();
    }

    /// The ASC's CPU stops: the firmware forgets everything.
    pub fn cpu_stopped(&mut self) {
        self.drain();
        self.control_waits = false;
        self.falls_asleep = None;
        self.state = FirmwareState::default();
        self.fault.store(0, Ordering::SeqCst);
        self.hardware().users.clear();
    }

    /// The CPU started again and the AP keeps the endpoints (card #3095):
    /// the firmware takes back the state that it kept in RAM, `kept`, with
    /// no fault and the magic number of this start.
    pub fn resume(&mut self, kept: FirmwareState) {
        log::info!("{}: the firmware takes back its state", self.id);
        self.state = FirmwareState {
            magic_pending: self.state.magic_pending,
            fault_info: 0,
            asleep: false,
            ..kept
        };
        self.control_waits = self.takes_messages_late();
    }

    /// The firmware goes to sleep: its RTKit leaves `ON` at the AP's word.
    /// It answers the driver's request by clearing it
    /// ([`initdata::SleepRequest`], G87 and G2272, mark TR). `true` as
    /// [`Self::settle`].
    ///
    /// The jobs that are ready end first, for [`SLEEP_DRAIN_NS`] at most. What
    /// is left stays in the queues, which the firmware goes on with when it
    /// wakes.
    ///
    /// At 27.3.1 the vCPU does not wait for them: the firmware
    /// [`Self::falls_asleep`] until the end of the last one.
    pub fn sleeps(&mut self) -> bool {
        let since = (self.call_clock)();
        if self.flight.is_some() && self.takes_messages_late() {
            self.falls_asleep = Some(since);
            return false;
        }
        let mut ring = false;
        while self.flight.is_some() {
            ring |= self.settle();
            self.state.asleep = self.slept_enough(since);
            ring |= self.look();
        }
        self.sleep_now();
        ring
    }

    /// Whether the firmware ends its jobs before a sleep. The AP gets nothing
    /// in that time, and the acknowledgement of the sleep after it.
    pub fn falls_asleep(&self) -> bool {
        self.falls_asleep.is_some()
    }

    /// Whether no further job starts before a sleep that began at `since`.
    fn slept_enough(&self, since: u64) -> bool {
        (self.call_clock)().saturating_sub(since) >= SLEEP_DRAIN_NS
    }

    /// The firmware sleeps, with no job in the air, and answers the driver's
    /// request.
    fn sleep_now(&mut self) {
        self.falls_asleep = None;
        self.state.asleep = true;
        if !self.state.queues.idle() {
            log::info!("{}: the firmware sleeps with work in its queues", self.id);
        }
        let Some(init) = &self.state.init else {
            return;
        };
        let request = &init.version.table().sleep_request;
        let at = init.address + request.structure;
        let Ok(structure) = self.vm.read_u64(at) else {
            return;
        };
        let request = structure.wrapping_add(request.word);
        if self.vm.read_u32(request).is_ok_and(|word| word != 0) {
            let done = self.vm.write_u32(request, 0).is_ok();
            log::info!(
                "{}: the firmware sleeps, the driver's request is {}",
                self.id,
                if done { "answered" } else { "not writable" }
            );
        }
    }

    /// The firmware is awake again with no start of its CPU: the AP put its
    /// RTKit back to `ON`.
    pub fn wakes(&mut self) -> bool {
        self.falls_asleep = None;
        self.state.asleep = false;
        self.look()
    }

    /// The power domain `ps_gfx` goes off: the GPU keeps nothing.
    pub fn power_off(&mut self) {
        log::info!(
            "{}: the power domain is off: the GPU keeps nothing",
            self.id
        );
        self.cpu_stopped();
        // To free all that the renderer keeps takes long, and this is a write
        // of a vCPU into the power manager, whose lock the other vCPUs wait
        // for: 738 ms, and the guest ended with a spinlock timeout (G2370,
        // card #3695). The render thread frees it before it runs a job again.
        if self.thread.is_some() {
            self.hardware().lost = true;
        } else {
            self.hardware().renderer.reset();
        }
    }

    /// The power domain `ps_gfx` is on again: the firmware waits for the
    /// driver to start its CPU.
    pub fn power_on(&mut self) {
        log::info!("{}: the power domain is on", self.id);
    }

    /// What waits is done when it can be: the magic number when the
    /// handoff lock is free, the queues whose jobs wait for the lock or a
    /// barrier, the `Flag` that waits for room in the event channel.
    /// `true` when the driver is to get the receive doorbell.
    pub fn poll(&mut self) -> bool {
        self.timed(Self::look)
    }

    /// [`Self::poll`], inside a call that is timed already.
    fn look(&mut self) -> bool {
        let mut ring = false;
        if self.flight.is_some()
            && let Some(landed) = self.thread.as_ref().and_then(RenderThread::landed)
        {
            ring = self.land(landed);
        }
        self.stop_late_job();
        if self.state.magic_pending {
            let handoff = Handoff::new(self.vm.memory(), self.regions.handoff);
            if handoff.write_magic(self.version().table().magic) {
                self.state.magic_pending = false;
                log::info!("{}: the firmware is in the handoff", self.id);
            }
        }
        // A pipe message the driver rang no doorbell for (card #2867).
        let waits = self
            .state
            .init
            .as_ref()
            .is_some_and(|init| queue::pipe_message_waits(&self.vm, &init.pipes));
        if let Some(since) = self.falls_asleep {
            self.state.asleep = self.slept_enough(since);
        }
        // G2675: the build takes too long for the driver. The render starts
        // again, fails as late, and with its end the request has its answer.
        // The build goes on for the next render.
        let queues = &mut self.state.queues;
        let limit = self.asked.saturating_add(HALT_BUILDS_NS);
        queues.no_waits = self.halting.is_some() && (self.call_clock)() >= limit;
        if queues.no_waits {
            queues.builds.clear();
        }
        // G3520: nothing that can take long gets in front of the answer.
        queues.open_halt = self.halting.map(|_| queue::OpenHalt {
            awaited: self.awaited.clone(),
            renders: (self.call_clock)() < self.asked.saturating_add(HALT_OTHERS_NS),
        });
        if !self.state.queues.idle() || waits {
            ring |= self.with_engine(|engine, state, init| {
                engine.take_pipe_messages(&init.pipes, &mut state.queues);
                engine.resume(&mut state.queues);
                engine.run(&mut state.queues);
            });
        }
        // The job that waited for a pipeline went with its context.
        if self.flight.is_none() {
            let queues = &self.state.queues.queues;
            self.awaited
                .retain(|info| queues.iter().any(|queue| queue.info == *info));
        }
        if self.flight.is_none()
            && self.awaited.is_empty()
            && let Some(number) = self.halting.take()
        {
            ring |= self.answer_halt(number);
        }
        if self.control_waits {
            ring |= self.device_control();
        }
        if self.falls_asleep() && self.flight.is_none() {
            self.sleep_now();
        }
        ring
    }

    /// Run `f` with the job engine over the firmware's state, and then send
    /// what fired: `true` when a `Flag` went into the event channel.
    fn with_engine(
        &mut self,
        f: impl FnOnce(&mut Engine<'_>, &mut FirmwareState, &InitData),
    ) -> bool {
        let Some(init) = self.state.init.clone() else {
            return false;
        };
        let clock = self.clock.clone();
        let offset = self.clock_offset;
        let latest = std::cell::Cell::new(self.state.last_timestamp);
        let now = || {
            // Monotonic across a restore: never before the last one.
            let now = clock().wrapping_add(offset).max(latest.get());
            latest.set(now);
            now
        };
        let flew = self.flight.is_some();
        let mut engine = Engine {
            vm: &self.vm,
            hardware: &mut self.hardware,
            thread: self.thread.as_ref(),
            flight: &mut self.flight,
            held: self.held || self.state.asleep,
            next: &mut self.next,
            handoff: self.regions.handoff,
            ran: &mut self.ran,
            clock: &now,
            notes: Vec::new(),
            jobs: [0; 3],
            table: init.version.table(),
            globals: init.globals,
            fw_status: init.fw_status,
            fault_info: &self.fault,
            said: Vec::new(),
        };
        f(&mut engine, &mut self.state, &init);
        let sent = engine.send_events(&init.event, &mut self.state.queues);
        let notes = std::mem::take(&mut engine.notes);
        let said = std::mem::take(&mut engine.said);
        let jobs = engine.jobs;
        drop(engine);
        if self.flight.is_some() && !flew {
            self.flown = (self.call_clock)();
        }
        self.state.last_timestamp = latest.get();
        for note in notes {
            self.once(note);
        }
        for line in said {
            log::info!("{}: {line}", self.id);
        }
        for (pipe, (total, new)) in self.state.queues.jobs.iter_mut().zip(jobs).enumerate() {
            if *total == 0 && new > 0 {
                let name = ["vertex", "fragment", "compute"][pipe];
                log::info!("{}: the first {name} job is done", self.id);
            }
            // N1 of #1846: every job at debug, under a target of its own,
            // so that a seam can count the render jobs of a render pass
            // (a suspended one is two of each).
            for n in *total + 1..=*total + new {
                let name = ["vertex", "fragment", "compute"][pipe];
                log::debug!(target: JOB_LOG, "{}: {name} job {n} is done", self.id);
            }
            *total += new;
        }
        sent
    }

    /// A message of the AP to a started application endpoint.
    pub fn receive(&mut self, rtkit: &mut Rtkit, ep: u8, msg: u64) {
        self.timed(|firmware| firmware.take(rtkit, ep, msg));
    }

    /// [`Self::receive`], inside a call that is timed already.
    fn take(&mut self, rtkit: &mut Rtkit, ep: u8, msg: u64) {
        let mut ring = self.look();
        let table = self.version().table();
        match (ep, msg_type(msg)) {
            (EP_FIRMWARE, MSG_INIT) => {
                // Card YC4, stop G5: Apple's driver of 13.5 puts
                // `Initialize` into the ring before this message and rings
                // no doorbell for it (measured on the model: the write
                // pointer is 1 here, and no doorbell follows for 60 s). So
                // the firmware looks at the device control channel when
                // it has the init data.
                ring |= self.drain();
                self.init(msg);
                ring |= self.device_control();
            }
            (EP_DOORBELL, kind) if kind == table.tx_doorbell => {
                ring |= self.doorbell(msg & 0xffff_ffff_ffff)
            }
            (EP_DOORBELL, kind)
                if Some(kind) == table.pipe_doorbell && msg & 0xffff_ffff_ffff <= 0xf =>
            {
                ring |= self.doorbell(msg & 0xf)
            }
            (EP_DOORBELL, kind) if Some(kind) == table.fwctl_doorbell => {
                ring |= self.with_engine(|engine, _, init| engine.fwctl(&init.fwctl))
            }
            (EP_DOORBELL, kind) if Some(kind) == table.halt && self.state.init.is_none() => {
                self.once("a halt before the init message".into());
            }
            (EP_DOORBELL, kind) if Some(kind) == table.halt => {
                ring |= self.request_halt(msg & 0xffff_ffff_ffff);
            }
            _ => self.once(format!(
                "a message {msg:#x} on endpoint {ep:#x}, which the driver does not send"
            )),
        }
        if ring {
            rtkit.send_app(EP_FIRMWARE, MSG_RX_DOORBELL << MSG_SHIFT);
        }
    }

    /// The interface that the firmware speaks: a snapshot's init data names
    /// its own.
    fn version(&self) -> initdata::Version {
        match (&self.state.init, &self.interface) {
            (Some(init), _) => init.version,
            (None, Ok(version)) => *version,
            (None, Err(_)) => initdata::Version::default(),
        }
    }

    /// The init data at the kernel VA `address` by the interface of the
    /// guest's release, or why the model refuses it.
    fn read_init(&self, address: u64) -> Result<InitData, String> {
        match &self.interface {
            Ok(version) => {
                initdata::read(&self.vm, address, *version).map_err(|refusal| refusal.to_string())
            }
            Err(release) => Err(format!(
                "the model has no GPU firmware interface of macOS {release}"
            )),
        }
    }

    /// The init message: the init data's kernel VA in its low 44 bits.
    fn init(&mut self, msg: u64) {
        let address = kernel_va(msg);
        match self.read_init(address) {
            Ok(init) => {
                if init.version.table().ver_info.is_none() {
                    self.once(format!(
                        "the version words of the init data are not compared: the model does not know those of {:?}",
                        init.version
                    ));
                }
                log::info!(
                    "{}: the init data of {:?} at {address:#x}: device control at {:#x}, events at {:#x}",
                    self.id,
                    init.version,
                    init.device_control.ring,
                    init.event.ring
                );
                self.state.init = Some(init);
                self.state.initialized = false;
            }
            Err(refusal) => {
                // GD8: one line, and the firmware stays without init data.
                log::warn!("{}: the init data is refused: {refusal}", self.id);
                self.state.init = None;
            }
        }
    }

    /// A doorbell: `true` when the driver is to get the receive doorbell.
    fn doorbell(&mut self, which: u64) -> bool {
        if self.state.init.is_none() {
            self.once(format!("a doorbell {which:#x} before the init message"));
            return false;
        }
        match which {
            DOORBELL_DEVCTRL => self.device_control(),
            DOORBELL_KICKFW => self.with_engine(|engine, state, init| {
                engine.take_pipe_messages(&init.pipes, &mut state.queues);
                engine.run(&mut state.queues)
            }),
            // The four sets of pipes, by priority: 0xe is the compute pipe of
            // the last, which the driver of macOS 13.5 rings (card #3220).
            0..=0xf => self.with_engine(|engine, state, init| {
                engine.pipe_doorbell(&init.pipes, &mut state.queues, which);
                engine.run(&mut state.queues);
            }),
            _ => {
                self.once(format!(
                    "a doorbell {which:#x}, which the driver does not ring"
                ));
                false
            }
        }
    }

    /// Whether the state can come with a message that waits in the device
    /// control channel, where a look takes it.
    fn takes_messages_late(&self) -> bool {
        let init = self.state.init.as_ref();
        init.is_some_and(|init| init.version != initdata::Version::V13_5)
    }

    /// Take every message of the device control channel, from the read
    /// pointer in its state, which only the firmware writes, to the write
    /// pointer. `true` when the driver is to get the receive doorbell.
    fn device_control(&mut self) -> bool {
        self.control_waits = false;
        let Some((ring, version)) = self
            .state
            .init
            .as_ref()
            .map(|init| (init.device_control, init.version))
        else {
            return false;
        };
        let mut ring_ap = false;
        let pointers = self
            .vm
            .read_u32(ring.state + state::READ_PTR)
            .and_then(|r| Ok((r, self.vm.read_u32(ring.state + state::WRITE_PTR)?)));
        let (mut rptr, wptr) = match pointers {
            Ok(pointers) => pointers,
            Err(fault) => {
                self.once(format!("the device control channel does not map: {fault}"));
                return false;
            }
        };
        if rptr >= ring.count || wptr >= ring.count {
            self.once(format!(
                "the device control channel's pointers {rptr} and {wptr} are past its {} messages",
                ring.count
            ));
            return false;
        }
        while rptr != wptr {
            let at = ring.ring + u64::from(rptr) * version.table().device_control_size;
            match self.vm.read_u32(at) {
                Ok(kind) if kind == version.table().initialize => {
                    log::info!("{}: Initialize", self.id);
                    self.state.initialized = true;
                    // The renderer in a job is prepared.
                    if let Some(hardware) = self.hardware.as_mut() {
                        hardware.renderer.prepare();
                    }
                }
                Ok(kind) if kind == version.table().destroy_context.kind => {
                    // A cache flush for the driver when either context
                    // byte is 0xff, and for the model: its translations go
                    // (GF7). Otherwise the queues of the context go too.
                    let message = &version.table().destroy_context;
                    let read = || -> Result<([u8; 2], u64), uat::Fault> {
                        let mut ctx = [0u8; 2];
                        if let Some(flush) = message.flush {
                            self.vm.read(at + flush, &mut ctx)?;
                        }
                        Ok((ctx, self.vm.read_u64(at + message.context)?))
                    };
                    let context = match read() {
                        Ok(([0xff, _] | [_, 0xff], _) | (_, 0)) => None,
                        Ok((_, context)) => Some(context),
                        Err(fault) => {
                            self.once(format!("a DestroyContext does not map: {fault}"));
                            None
                        }
                    };
                    log::debug!("{}: DestroyContext {context:x?}", self.id);
                    if let Some(context) = context {
                        // Its jobs end first, and the driver finds the
                        // message taken after its write.
                        let mut works = false;
                        ring_ap |= self.with_engine(|engine, state, _| {
                            works = engine.works_for(&state.queues, context);
                        });
                        if works && version == initdata::Version::V13_5 {
                            ring_ap |= self.drain();
                        } else if works {
                            // The vCPU goes on, and the message waits for the
                            // jobs ([`Self::look`]).
                            self.control_waits = true;
                            break;
                        }
                    }
                    ring_ap |= self.with_engine(|engine, state, _| {
                        engine.destroy_context(&mut state.queues, context);
                    });
                }
                Ok(kind) if kind == version.table().recover_channel.kind => {
                    let message = &version.table().recover_channel;
                    let read = || -> Result<(u32, u64, u32), uat::Fault> {
                        Ok((
                            self.vm.read_u32(at + message.pipe)?,
                            self.vm.read_u64(at + message.queue)?,
                            self.vm.read_u32(at + message.value)?,
                        ))
                    };
                    match read() {
                        Ok((pipe_type, queue, value)) => {
                            ring_ap |= self.with_engine(|engine, state, _| {
                                engine.recover_channel(&mut state.queues, pipe_type, queue, value);
                                engine.run(&mut state.queues);
                            });
                        }
                        Err(fault) => {
                            self.once(format!("a RecoverChannel does not map: {fault}"));
                        }
                    }
                }
                // The numbers below are those of 13.5.
                Ok(kind) if version != initdata::Version::V13_5 => self.once(format!(
                    "device control {kind:#x} is taken with no effect: its meaning is not known"
                )),
                Ok(kind @ device_control::GROW_TVB_ACK) => self.once(format!(
                    "device control {kind:#x} is taken with no effect (GX3)"
                )),
                Ok(kind @ device_control::AFTER_INITIALIZE) => self.once(format!(
                    "device control {kind:#x} is taken with no effect (YC4)"
                )),
                Ok(kind) => self.once(format!(
                    "device control {kind:#x}, which the driver does not send"
                )),
                Err(fault) => {
                    self.once(format!("a device control message does not map: {fault}"));
                    return ring_ap;
                }
            }
            rptr = (rptr + 1) % ring.count;
        }
        if let Err(fault) = self.vm.write_u32(ring.state + state::READ_PTR, rptr) {
            self.once(format!("the device control channel does not map: {fault}"));
        }
        ring_ap
    }

    pub fn reset(&mut self) {
        self.settle();
        self.control_waits = false;
        self.falls_asleep = None;
        self.state = FirmwareState::default();
        self.fault.store(0, Ordering::SeqCst);
        let hardware = self.hardware();
        hardware.users.clear();
        hardware.lost = false;
        hardware.renderer.reset();
    }

    /// The state for a snapshot. The caller settled the firmware: a job in
    /// the air is in no state.
    pub fn save(&self) -> FirmwareState {
        assert!(!self.flying(), "a job is in the air");
        FirmwareState {
            fault_info: self.fault.load(Ordering::SeqCst),
            ..self.state.clone()
        }
    }

    /// The state of a snapshot. Its timestamps carry on from the last one
    /// a job wrote, also in a new process whose clock starts at 0.
    pub fn restore(&mut self, state: FirmwareState) {
        self.settle();
        self.fault.store(state.fault_info, Ordering::SeqCst);
        self.clock_offset = state.last_timestamp.saturating_sub((self.clock)());
        self.state = state;
        self.falls_asleep = None;
        self.control_waits = self.takes_messages_late();
        let hardware = self.hardware();
        hardware.users.clear();
        hardware.lost = false;
        hardware.renderer.reset();
    }
}

#[cfg(test)]
mod astc_tests;
#[cfg(test)]
mod bg_kill_tests;
#[cfg(test)]
mod calls_tests;
#[cfg(test)]
mod cdm_tests;
#[cfg(test)]
mod cmdbuf_tests;
#[cfg(test)]
mod convert_tests;
#[cfg(test)]
mod dispatch_tests;
#[cfg(test)]
mod draw_bindings_tests;
#[cfg(test)]
mod draw_elide_tests;
#[cfg(test)]
mod draw_kill_tests;
#[cfg(test)]
mod etc_tests;
#[cfg(test)]
mod first_use_tests;
#[cfg(test)]
mod general_tests;
#[cfg(test)]
mod kept_tests;
#[cfg(test)]
mod kept_texture_tests;
#[cfg(test)]
mod kernel_image_tests;
#[cfg(test)]
mod page_overlap_tests;
#[cfg(test)]
mod register_call_tests;
#[cfg(test)]
mod register_texture_tests;
#[cfg(test)]
mod render_tests;
#[cfg(test)]
mod sampling_tests;
#[cfg(test)]
mod spares_tests;
#[cfg(test)]
mod target_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod texcache_tests;
#[cfg(test)]
mod texture_tests;
#[cfg(test)]
mod tilebuffer_tests;
#[cfg(test)]
mod vdm_tests;
#[cfg(test)]
mod write_back_tests;
#[cfg(test)]
mod written_rows_tests;
